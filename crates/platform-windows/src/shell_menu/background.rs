use super::*;
use windows::Win32::UI::WindowsAndMessaging::{AppendMenuW, MF_CHECKED, MF_POPUP};
use windows::core::w;
use xfm_platform::BackgroundAction as Action;

const START: u32 = 0x7100;
const ACTIONS: &[(Action, PCWSTR)] = &[
    (Action::Name, w!("名称")),
    (Action::Modified, w!("修改日期")),
    (Action::Kind, w!("类型")),
    (Action::Size, w!("大小")),
    (Action::Ascending, w!("递增")),
    (Action::Descending, w!("递减")),
    (Action::Hidden, w!("显示隐藏项")),
    (Action::Scrollbar, w!("显示滚动条")),
    (Action::Sidebar, w!("显示侧边栏")),
];

pub(super) fn action(command: u32) -> Option<Action> {
    ACTIONS
        .get(command.checked_sub(START)? as usize)
        .map(|item| item.0)
}

// 资源管理器的部分命令只能控制它自己的视图.保留 Shell 的位置及标题,
// 将查看和排序映射到当前 XFM 面板,避免对不可见的 IShellView 执行命令.
pub(super) fn adapt(
    root: HMENU,
    context: &IContextMenu,
    checked: &[Action],
    removed: &RefCell<Vec<Menu>>,
) -> Result<()> {
    // 仅在创建菜单的 STA 线程上执行,所有字符串在调用中由系统复制.
    unsafe {
        for i in (0..GetMenuItemCount(Some(root))).rev() {
            let sub = GetSubMenu(root, i);
            if sub.is_invalid() {
                continue;
            }
            let label = theme::menu_label(root, i as u32);
            let key = xfm_platform::menu_label_key(&label);
            let verbs = (0..GetMenuItemCount(Some(sub)))
                .filter_map(|j| {
                    let id = GetMenuItemID(sub, j);
                    (FIRST_SHELL..=LAST_SHELL)
                        .contains(&id)
                        .then(|| verb(context, id))
                        .flatten()
                })
                .collect::<Vec<_>>();
            let range = if verbs.iter().any(|v| v.starts_with("viewlogical")) {
                Some(6..9)
            } else if verbs.iter().any(|v| v == "sortascending") {
                Some(0..6)
            } else if verbs.iter().any(|v| v == "groupascending")
                || matches!(
                    key.as_str(),
                    "授予访问权限" | "give access to" | "share with" | "共享"
                )
            {
                None
            } else {
                continue;
            };
            RemoveMenu(root, i as u32, MF_BYPOSITION)?;
            removed.borrow_mut().push(Menu(sub));
            if let Some(range) = range {
                let popup = Menu(CreatePopupMenu()?);
                for index in range {
                    if index == 4 {
                        AppendMenuW(popup.0, MF_SEPARATOR, 0, None)?;
                    }
                    let (action, text) = ACTIONS[index];
                    let mut flags = MF_STRING;
                    if checked.contains(&action) {
                        flags |= MF_CHECKED;
                    }
                    AppendMenuW(popup.0, flags, START as usize + index, text)?;
                }
                let title = label.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
                InsertMenuW(
                    root,
                    i as u32,
                    MF_BYPOSITION | MF_POPUP,
                    popup.0.0 as usize,
                    PCWSTR(title.as_ptr()),
                )?;
                // 子菜单已交给父菜单统一销毁.
                std::mem::forget(popup);
            }
        }
    }
    Ok(())
}
