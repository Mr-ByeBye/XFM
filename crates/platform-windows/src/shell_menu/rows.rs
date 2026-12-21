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

pub(super) fn choose(hwnd: HWND, ctx: &MenuMessages<'_>, pins: &[String]) -> Result<u32> {
    let mut table = Vec::new();
    let mut parent = 0;
    let mut menu = ctx.root;
    let mut depth = 0;
    // 同一 STA 内同步发送初始化消息给私有 owner, 在菜单及子类销毁前结束所有读取.
    loop {
        let mut rows = Vec::new();
        let priority = parent == 0 && !pins.is_empty();
        let mut early = Vec::new();
        unsafe {
            for pos in 0..GetMenuItemCount(Some(menu)).min(LIMIT as i32) {
                if table.len() >= LIMIT {
                    break;
                }
                let flags = GetMenuState(menu, pos as u32, MF_BYPOSITION);
                if flags == u32::MAX {
                    continue;
                }
                let separator = flags & MF_SEPARATOR.0 != 0;
                let label = theme::menu_label(menu, pos as u32);
                let child = GetSubMenu(menu, pos);
                let submenu = !child.is_invalid();
                let command = GetMenuItemID(menu, pos);
                if !separator
                    && (label.trim().is_empty()
                        || (!submenu
                            && !(FIRST_SHELL..ctx.end).contains(&command)
                            && background::action(command).is_none()))
                {
                    continue;
                }
                let enabled = !separator
                    && flags & (MF_DISABLED.0 | MF_GRAYED.0) == 0
                    && (!submenu || depth < 6);
                let pinned =
                    priority && !separator && pins.contains(&xfm_platform::menu_label_key(&label));
                let verb = if (!priority || pinned) && !separator && !submenu && command < ctx.end {
                    verb(ctx.context, command).unwrap_or_default()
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
                let row = ShellRow {
                    id,
                    label,
                    verb,
                    submenu,
                    enabled,
                    checked: flags & MF_CHECKED.0 != 0,
                };
                if pinned {
                    early.push(row.clone())
                }
                rows.push(row);
            }
        }
        // 先完成固定项的命令查询. 不等其他扩展逐项返回 GetCommandString.
        // 两次回包共用本次 table, 提前收到的选择仍须在下面复核.
        if priority {
            if !early.is_empty() {
                host::pins(early)?;
            }
            for (row, item) in rows.iter_mut().zip(&table) {
                if !row.submenu
                    && !row.label.is_empty()
                    && item.command < ctx.end
                    && !pins.contains(&xfm_platform::menu_label_key(&row.label))
                {
                    row.verb = verb(ctx.context, item.command).unwrap_or_default();
                }
            }
        }
        let id = host::present(parent, rows)?;
        if id == 0 {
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
            parent = id;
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
