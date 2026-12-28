use super::*;
use std::collections::VecDeque;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use xfm_platform::ShellLabel;

// 动态子菜单必须在用户展开时才可读取.不主动展开第三方扩展,也不持久化历史标题.
static RECENT: std::sync::Mutex<VecDeque<String>> = std::sync::Mutex::new(VecDeque::new());
pub(super) fn observed() -> Vec<String> {
    RECENT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

pub(super) fn display(label: &str) -> String {
    let text = xfm_platform::shell_caption(label);
    if let Some(template) = xfm_platform::archive_template(&text) {
        return template.to_owned();
    }
    let text = text.trim_end_matches(['…', '.']).trim();
    if let Some((head, key)) = text.rsplit_once('(')
        && key
            .strip_suffix(')')
            .is_some_and(|k| k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric())
    {
        return head.trim().to_owned();
    }
    text.to_owned()
}

pub(super) fn remember(label: &str) {
    let label = display(label);
    if label.is_empty() {
        return;
    }
    {
        let mut items = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        if !items.contains(&label) {
            if items.len() >= 192 {
                items.pop_front();
            }
            items.push_back(label);
        }
    }
}

pub(crate) fn recent_labels() -> Vec<String> {
    let mut labels: Vec<_> = XFM_ITEMS
        .iter()
        .map(|(_, label, _)| xfm_core::tr(label).to_owned())
        .collect();
    labels.extend(observed());
    labels
}

// 一级菜单句柄只在本次 STA 查询期间有效, 不主动触发动态子菜单
fn label_at(menu: HMENU, position: i32) -> Option<ShellLabel> {
    let name = display(&theme::menu_label(menu, position as u32));
    if name.is_empty() {
        return None;
    }
    let submenu = !unsafe { GetSubMenu(menu, position) }.is_invalid();
    Some(ShellLabel { name, submenu })
}

// 在独立的 STA 工作线程上查询示例, 不调用任何 Shell 命令
pub(crate) fn labels(
    samples: Vec<PathBuf>,
    blocked: &[String],
    background: bool,
    drive: bool,
) -> Result<Vec<ShellLabel>> {
    let Some(directory) = samples.first() else {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    };
    let paths = if background {
        &[][..]
    } else {
        samples.as_slice()
    };
    // 在独立进程内一次读取真实选区. 不合并其他目录, 历史菜单或 XFM.exe 的项目.
    unsafe {
        OleInitialize(None)?;
    }
    let result = (|| {
        super::filter::install(blocked)?;
        let (context, _view) = context_for(HWND::default(), directory, paths)?;
        let removed = RefCell::new(Vec::new());
        // 菜单, 子菜单和 Shell 视图均在当前 STA 释放后再反初始化.
        let menu = Menu(unsafe { CreatePopupMenu()? });
        let flags = if paths.len() == 1 && !drive {
            CMF_CANRENAME
        } else {
            CMF_NORMAL
        };
        let count = unsafe {
            context.QueryContextMenu(
                menu.0,
                0,
                FIRST_SHELL,
                LAST_SHELL,
                flags | CMF_ASYNCVERBSTATE,
            )
        };
        count.ok()?;
        let end = (FIRST_SHELL + (count.0 as u32 & 0xffff)).min(LAST_SHELL + 1);
        if background {
            super::background::adapt(menu.0, &context, &[], &removed)?;
        }
        let mut labels = Vec::new();
        let count = unsafe { GetMenuItemCount(Some(menu.0)) };
        for i in 0..count.min(crate::shell_worker::MAX_CATALOG_LABELS as i32) {
            let Some(label) = label_at(menu.0, i) else {
                continue;
            };
            if !label.submenu {
                let command = unsafe { GetMenuItemID(menu.0, i) };
                if !(FIRST_SHELL..end).contains(&command) {
                    continue;
                }
                let action = verb(&context, command).unwrap_or_default();
                if !xfm_platform::show_shell_command(&action, drive, paths.len()) {
                    continue;
                }
            }
            labels.push(label);
        }
        Ok(labels)
    })();
    unsafe { OleUninitialize() };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        Win32::UI::WindowsAndMessaging::{AppendMenuW, MF_POPUP},
        core::w,
    };

    #[test]
    fn identical_titles_use_native_submenu_handles_not_brand_names() {
        // 合成菜单仅由测试线程使用, 成功挂接后由父菜单统一释放子菜单
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 5, w!("Example (&X)")).unwrap();
            let child = Menu(CreatePopupMenu().unwrap());
            AppendMenuW(menu.0, MF_POPUP, child.0.0 as usize, w!("Example (&X)")).unwrap();
            std::mem::forget(child);
            AppendMenuW(menu.0, MF_SEPARATOR, 0, None).unwrap();
        }
        for (position, submenu) in [(0, false), (1, true)] {
            assert_eq!(
                label_at(menu.0, position),
                Some(ShellLabel {
                    name: "Example".into(),
                    submenu
                })
            );
        }
        assert_eq!(label_at(menu.0, 2), None);
    }
}
