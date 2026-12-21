use super::*;
use std::collections::VecDeque;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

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

// 在独立的 STA 工作线程上查询示例,不调用任何 Shell 命令.
pub(crate) fn labels(samples: Vec<PathBuf>, blocked: &[String]) -> Result<Vec<String>> {
    let mut labels = Vec::new();
    unsafe {
        OleInitialize(None)?;
    }
    if let Err(e) = super::filter::install(blocked) {
        // 与本线程成功的 OleInitialize 配对.
        unsafe { OleUninitialize() };
        return Err(e);
    }
    for path in samples {
        let result = (|| -> Result<()> {
            let context: IContextMenu = items_ui_object(HWND::default(), &[path])?;
            let menu = Menu(unsafe { CreatePopupMenu()? });
            // 菜单和上下文均在本次迭代结束前释放.
            unsafe {
                context
                    .QueryContextMenu(
                        menu.0,
                        0,
                        FIRST_SHELL,
                        LAST_SHELL,
                        CMF_CANRENAME | CMF_ASYNCVERBSTATE,
                    )
                    .ok()?;
            }
            for i in 0..unsafe { GetMenuItemCount(Some(menu.0)) } {
                let name = display(&theme::menu_label(menu.0, i as u32));
                if !name.is_empty() && !labels.contains(&name) {
                    labels.push(name);
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("无法枚举一组右键菜单: {}", error.code());
        }
    }
    unsafe {
        OleUninitialize();
    }
    Ok(labels)
}
