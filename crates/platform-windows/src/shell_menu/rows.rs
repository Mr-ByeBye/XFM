//! 句柄,命令编号和动态子菜单仅在这一轮 STA 会话内有效. UI 只持有本轮的行号.
use super::*;
use windows::Win32::UI::WindowsAndMessaging::{
    IsMenu, MF_CHECKED, MF_DISABLED, MF_GRAYED, SendMessageW,
};
use xfm_platform::ShellRow;
const SUB: u32 = 0x10000;
const LIMIT: usize = 512;
#[derive(Clone, Copy)]
struct Item {
    menu: HMENU,
    pos: i32,
    child: HMENU,
    command: u32,
    depth: u8,
    enabled: bool,
}

fn valid_command(command: u32, end: u32, is_background: bool) -> bool {
    (FIRST_SHELL..end).contains(&command)
        || (is_background && background::action(command).is_some())
}

// 经典扩展有时同时返回多个组或单条命令. 只自动进入唯一且可用的同名组
fn cascade_id(rows: &[ShellRow], label: &str) -> Option<u32> {
    let mut matches = rows
        .iter()
        .filter(|r| xfm_platform::shell_caption(&r.label).eq_ignore_ascii_case(label));
    let child = matches.next()?;
    (matches.next().is_none()
        && child.submenu
        && child.enabled
        && (SUB + 1..2 * SUB).contains(&child.id))
    .then_some(child.id)
}

pub(super) fn snapshot(menu: HMENU, context: &IContextMenu, end: u32) -> Vec<ShellRow> {
    read_rows(menu, context, end, false, 0, &mut Vec::new())
}

fn read_rows(
    menu: HMENU,
    context: &IContextMenu,
    end: u32,
    is_background: bool,
    depth: u8,
    table: &mut Vec<Item>,
) -> Vec<ShellRow> {
    // 只读本 STA 仍持有的菜单和命令接口. 子菜单与命令编号随本轮会话释放
    let mut rows = Vec::new();
    unsafe {
        for pos in 0..GetMenuItemCount(Some(menu)).min(LIMIT as i32) {
            if table.len() >= LIMIT {
                break;
            }
            let flags = GetMenuState(menu, pos as u32, MF_BYPOSITION);
            if flags == u32::MAX {
                continue;
            }
            let separator = is_separator(flags);
            let label = theme::menu_label(menu, pos as u32);
            let child = GetSubMenu(menu, pos);
            let submenu = !child.is_invalid();
            let command = GetMenuItemID(menu, pos);
            if !separator
                && (label.trim().is_empty()
                    || (!submenu && !valid_command(command, end, is_background)))
            {
                continue;
            }
            let enabled =
                !separator && flags & (MF_DISABLED.0 | MF_GRAYED.0) == 0 && (!submenu || depth < 6);
            let verb = if !separator && !submenu && (FIRST_SHELL..end).contains(&command) {
                verb(context, command).unwrap_or_default()
            } else {
                String::new()
            };
            table.push(Item {
                menu,
                pos,
                child,
                command,
                depth,
                enabled,
            });
            let id = table.len() as u32 + if submenu { SUB } else { 0 };
            rows.push(ShellRow {
                origin: None,
                id,
                label,
                verb,
                submenu,
                enabled,
                checked: flags & MF_CHECKED.0 != 0,
            });
        }
    }
    rows
}

pub(super) fn choose(
    hwnd: HWND,
    ctx: &MenuMessages<'_>,
    is_background: bool,
    cascade: Option<&str>,
    learn: Option<(&[PathBuf], &[String])>,
    source: Option<u64>,
) -> Result<u32> {
    let mut skipped = 0;
    let mut table = Vec::new();
    let mut parent = 0;
    let mut menu = ctx.root;
    let mut depth = 0;
    // 同一 STA 内同步发送初始化消息给私有 owner, 在菜单及子类销毁前结束所有读取.
    loop {
        let mut rows = read_rows(menu, ctx.context, ctx.end, is_background, depth, &mut table);
        if depth == 0
            && let Some((paths, blocked)) = learn
        {
            pinned::origin::identify(paths, blocked, &mut rows);
        } else if depth == 0 && source.is_some() {
            for row in &mut rows {
                row.origin = source;
            }
        }
        let automatic = cascade.filter(|_| depth == 0);
        let id = if let Some(label) = automatic {
            let Some(child) = cascade_id(&rows, label) else {
                return Ok(0);
            };
            skipped = table.len();
            child
        } else {
            if skipped > 0
                && (table.len() >= LIMIT || (parent == 0 && !rows.iter().any(|r| r.enabled)))
            {
                return Ok(0);
            }
            let id = host::present(parent, rows)?;
            // 不能从管道选择未展示的任意外层命令
            if (id & 0xffff) as usize <= skipped {
                return Ok(0);
            }
            id
        };
        if id == 0 || id >= 2 * SUB {
            return Ok(0);
        }
        let Some(&item) = table.get(((id & 0xffff) as usize).wrapping_sub(1)) else {
            return Ok(0);
        };
        // 第三方扩展可能动态重建子菜单. 旧行失效时绝不按相同位置执行别的命令.
        unsafe {
            if !item.enabled
                || !IsMenu(item.menu).as_bool()
                || GetMenuState(item.menu, item.pos as u32, MF_BYPOSITION)
                    & (MF_DISABLED.0 | MF_GRAYED.0)
                    != 0
                || GetSubMenu(item.menu, item.pos) != item.child
                || GetMenuItemID(item.menu, item.pos) != item.command
            {
                return Ok(0);
            }
            if item.child.is_invalid() {
                return Ok(if id < SUB { item.command } else { 0 });
            }
            if id < SUB {
                return Ok(0);
            }
            parent = if automatic.is_some() { 0 } else { id };
            menu = item.child;
            depth = item.depth + 1;
            SendMessageW(
                hwnd,
                WM_INITMENUPOPUP,
                Some(WPARAM(menu.0 as usize)),
                Some(LPARAM(item.pos as isize)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_unique_live_submenu_can_be_entered_automatically() {
        let row = |id| ShellRow {
            origin: None,
            id,
            label: "Example Tool (&X)".into(),
            enabled: true,
            checked: false,
            submenu: true,
            verb: String::new(),
        };
        assert_eq!(cascade_id(&[row(SUB + 1)], "Example Tool"), Some(SUB + 1));
        assert_eq!(
            cascade_id(&[row(SUB + 1), row(SUB + 2)], "Example Tool"),
            None
        );
        assert_eq!(cascade_id(&[row(SUB + 1)], "Example"), None);
        for id in [0, 1, SUB, 2 * SUB] {
            assert_eq!(cascade_id(&[row(id)], "Example Tool"), None);
        }
        assert_eq!(
            cascade_id(
                &[ShellRow {
                    enabled: false,
                    ..row(SUB + 1)
                }],
                "Example Tool"
            ),
            None
        );
        assert_eq!(
            cascade_id(
                &[ShellRow {
                    submenu: false,
                    ..row(SUB + 1)
                }],
                "Example Tool"
            ),
            None
        );
        for label in [
            "",
            "..",
            "bad/path",
            "bad\\path",
            "{00000000-0000-0000-0000-000000000000}",
        ] {
            assert!(!xfm_platform::registered_menu_name(label));
        }
        assert!(xfm_platform::registered_menu_name("Example Tool"));
    }
    #[test]
    fn provider_commands_cannot_claim_xfm_or_background_ids() {
        for id in [0, 13, COPY_PATH, REVEAL, 0x7100, SUB, u32::MAX] {
            assert!(!valid_command(id, 13, false));
        }
        assert!(valid_command(FIRST_SHELL, 13, false));
        assert!(valid_command(12, 13, false));
        assert!(valid_command(0x7100, 13, true));
    }
}
