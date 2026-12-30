//! 在完整菜单已经取得后, 用同一选区核对已加载的本机处理器.
//! 来源提示不含可执行路径或命令编号. 每次都从当前注册和策略重新确认.
use super::*;
use discovery::{Classic, Selection};
use std::hash::{DefaultHasher, Hash, Hasher};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use xfm_platform::{ShellRow, shell_caption};

// 先用类标识的短摘要排除其他来源, 避免对无关的 DLL 重复访问文件系统.
// 这一步只用于排除, 仍须核对完整来源和当前注册策略
pub(super) fn class_tag(id: u128) -> u16 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish() as u16
}

fn stamp(c: &Classic) -> Option<u64> {
    let meta = c.dll.metadata().ok()?;
    let mut h = DefaultHasher::new();
    (
        c.class.to_u128(),
        c.dll.file_name()?,
        meta.len(),
        meta.modified().ok()?,
    )
        .hash(&mut h);
    // 最高位留给布局记录经双向核实的平铺来源
    let version = (h.finish() >> 17).max(1);
    Some((version << 16) | u64::from(class_tag(c.class.to_u128())))
}

fn registered(
    paths: &[PathBuf],
    blocked: &[String],
    target: Option<u64>,
) -> Option<Vec<(u64, Classic)>> {
    let selection = Selection::inspect(paths)?;
    let win = std::env::var_os("SystemRoot")?
        .to_string_lossy()
        .to_lowercase();
    let mut result = Vec::<(u64, Classic)>::new();
    let mut seen = std::collections::HashSet::new();
    for class in selection.classes() {
        let Ok(key) = CLASSES_ROOT.open(class) else {
            continue;
        };
        let Ok(entries) = key.open(r"shellex\ContextMenuHandlers") else {
            continue;
        };
        for (i, name) in entries.keys().ok()?.enumerate() {
            if i >= 128 {
                return None;
            }
            let Some(c) =
                discovery::candidate(&key, &name, None, blocked, target.map(|s| s as u16))
            else {
                continue;
            };
            if !seen.insert(c.class.to_u128())
                || c.dll.to_string_lossy().to_lowercase().starts_with(&win)
            {
                continue;
            }
            // 仅识别本次 Shell 菜单已经载入的实现, 不为探测启动陌生扩展.
            // GetModuleHandleW 只检查当前宿主, 不保留借来的模块句柄
            if target.is_none()
                && unsafe { GetModuleHandleW(&HSTRING::from(c.dll.as_os_str())) }.is_err()
            {
                continue;
            }
            let Some(id) = stamp(&c) else { continue };
            if target.is_none_or(|wanted| wanted == id) {
                if result.len() >= 16 {
                    return None;
                }
                result.push((id, c));
            }
        }
    }
    Some(result)
}

// 复用拖放已支持的真实文件列表. 只在扩展请求时才解析 Shell ID,
// 采样和执行使用同一格式. 无法用该数据对象复现的命令继续走完整菜单
fn activate(paths: &[PathBuf], source: &Classic) -> Option<IContextMenu> {
    let data = crate::exchange::path_data(paths).ok()?;
    initialize_with_data(&data, source.class, Some(HKEY(source.key.as_raw())))
}

pub(in crate::shell_menu) fn context(
    paths: &[PathBuf],
    blocked: &[String],
    id: u64,
) -> Option<IContextMenu> {
    let sources = registered(paths, blocked, Some(id))?;
    let [(_, source)] = sources.as_slice() else {
        return None;
    };
    activate(paths, source)
}

fn matches(row: &ShellRow, other: &ShellRow) -> bool {
    row.submenu == other.submenu
        && row.enabled == other.enabled
        && row.checked == other.checked
        && row.verb.eq_ignore_ascii_case(&other.verb)
        && shell_caption(&row.label) == shell_caption(&other.label)
}

fn annotate(rows: &mut [ShellRow], sources: &[(u64, Vec<ShellRow>)]) {
    for i in 0..rows.len() {
        let row = &rows[i];
        if row.label.is_empty()
            || !row.enabled
            || rows.iter().filter(|r| matches(row, r)).count() != 1
        {
            continue;
        }
        let mut found = sources
            .iter()
            .flat_map(|(id, items)| items.iter().filter(|r| matches(row, r)).map(move |_| *id));
        if let Some(id) = found.next()
            && found.next().is_none()
        {
            rows[i].origin = Some(id);
        }
    }
}

pub(in crate::shell_menu) fn identify(
    paths: &[PathBuf],
    blocked: &[String],
    rows: &mut [ShellRow],
) {
    let Some(sources) = registered(paths, blocked, None) else {
        return;
    };
    let mut observed = vec![];
    for (id, c) in sources {
        let Some(context) = activate(paths, &c) else {
            continue;
        };
        // 仅在独立宿主 STA 读取一级菜单. 菜单先于 COM 对象销毁, 不调用任何操作
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let menu = Menu(menu);
            let flags = if paths.len() == 1 {
                CMF_CANRENAME
            } else {
                CMF_NORMAL
            };
            let hr = context.QueryContextMenu(
                menu.0,
                0,
                FIRST_SHELL,
                LAST_SHELL,
                flags | windows::Win32::UI::Shell::CMF_SYNCCASCADEMENU,
            );
            if hr.is_err() {
                continue;
            }
            let end = (FIRST_SHELL + (hr.0 as u32 & 0xffff)).min(LAST_SHELL + 1);
            observed.push((id, rows::snapshot(menu.0, &context, end)));
        }
    }
    annotate(rows, &observed);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(name: &str) -> ShellRow {
        ShellRow {
            id: 1,
            label: name.to_owned(),
            verb: "".into(),
            submenu: false,
            enabled: true,
            checked: false,
            origin: None,
        }
    }
    #[test]
    fn source_is_never_guessed_by_position_or_partial_title() {
        let mut root = [
            row("Test"),
            row("Test"),
            row("Open here"),
            row("Pack"),
            row("Other"),
        ];
        let mut disabled = row("Other");
        disabled.enabled = false;
        annotate(
            &mut root,
            &[
                (1, vec![row("Test"), row("Pack"), disabled]),
                (2, vec![row("Pack"), row("Open here(&A)")]),
            ],
        );
        assert_eq!(root.map(|r| r.origin), [None, None, Some(2), None, None]);
    }
}
