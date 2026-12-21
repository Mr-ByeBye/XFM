use super::*;
use crate::tab::DirectoryTab;
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
};

const BUTTON: f32 = 24.;

#[derive(Clone, Copy)]
enum Action {
    Back,
    Forward,
    Up,
    Refresh,
}

impl Action {
    const ALL: [Self; 4] = [Self::Back, Self::Forward, Self::Up, Self::Refresh];

    fn enabled(self, tab: &DirectoryTab) -> bool {
        match self {
            Self::Back => tab.can_step(false),
            Self::Forward => tab.can_step(true),
            Self::Up => tab.can_go_up(),
            Self::Refresh => true,
        }
    }

    fn item(self, tab: &DirectoryTab) -> (&'static str, &'static str) {
        match self {
            Self::Back => ("back", xfm_core::tr("后退")),
            Self::Forward => ("forward", xfm_core::tr("前进")),
            Self::Up => ("up", xfm_core::tr("返回上级")),
            Self::Refresh if tab.search.active() => ("refresh", xfm_core::tr("刷新搜索结果")),
            Self::Refresh => ("refresh", xfm_core::tr("刷新当前目录")),
        }
    }

    fn run(
        self,
        workspace: &mut Workspace,
        id: PaneId,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        // 菜单显示期间标签或历史可能改变,按点击所在栏重新核对.
        let tab = workspace.pane(id).tab();
        if tab.id != tab_id || !self.enabled(tab) {
            return;
        }
        workspace.activate_pane(id, window, cx);
        workspace.pane(id).list_focus.focus(window);
        match self {
            Self::Back => workspace.step_in(id, false, window, cx),
            Self::Forward => workspace.step_in(id, true, window, cx),
            Self::Up => workspace.up(window, cx),
            Self::Refresh => workspace.refresh_directory(id, window, cx),
        }
    }
}

// 为当前位置,折叠路径和编辑空白留出空间.后退,前进成对保留.
fn visible_buttons(width: f32) -> usize {
    if width >= theme::MIN_PANE + BUTTON * 3. {
        4
    } else if width >= theme::MIN_PANE - 1. {
        2
    } else {
        0
    }
}

pub(super) fn buttons(
    id: PaneId,
    tab: &DirectoryTab,
    width: f32,
    p: Palette,
    cx: &Context<Workspace>,
) -> (Div, f32) {
    let (visible, hidden) = Action::ALL.split_at(visible_buttons(width));
    let tab_id = tab.id;
    let mut row = div().flex().flex_none().items_center();
    for &action in visible {
        let (symbol, label) = action.item(tab);
        let disabled = !action.enabled(tab);
        row = row.child(
            Button::new((symbol, id.index()))
                .ghost()
                .small()
                .compact()
                .flex_none()
                .size(px(BUTTON))
                .px_0()
                .child(icon(symbol).size(px(15.)))
                .tooltip(label)
                .disabled(disabled)
                .when(disabled && crate::icons::color_enabled(cx), |b| {
                    b.opacity(0.38)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    action.run(this, id, tab_id, window, cx);
                })),
        );
    }
    if !hidden.is_empty() {
        let owner = cx.weak_entity();
        row = row.child(
            // 与路径折叠按钮一致,弹出菜单后不要让悬浮提示遮住第一项.
            tool(("address-more", id.index()), "down", None)
                .size(px(BUTTON))
                .dropdown_menu(move |menu, _, cx| {
                    let Some(workspace) = owner.upgrade() else {
                        return menu;
                    };
                    let tab = workspace.read(cx).pane(id).tab();
                    hidden.iter().fold(menu, |menu, &action| {
                        let owner = owner.clone();
                        menu.item(
                            PopupMenuItem::new(action.item(tab).1)
                                .disabled(tab.id != tab_id || !action.enabled(tab))
                                .on_click(move |_, window, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        action.run(this, id, tab_id, window, cx)
                                    });
                                }),
                        )
                    })
                }),
        );
    }
    let divider = div().mx(theme::GAP).w(px(1.)).h(px(16.)).bg(p.border);
    let count = visible.len() + usize::from(!hidden.is_empty());
    (
        row.child(divider),
        BUTTON * count as f32 + f32::from(theme::GAP) * 2. + 1.,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_panes_keep_history_together_and_reserve_the_address() {
        assert_eq!(visible_buttons(720.), 4);
        assert_eq!(visible_buttons(theme::MIN_PANE), 2);
        assert_eq!(visible_buttons(280.), 0);
    }

    #[test]
    fn history_state_uses_the_target_tab_even_with_identical_paths() {
        let mut first = DirectoryTab::new(1, "root".into());
        let second = DirectoryTab::new(2, "root/config".into());
        let request = first
            .navigation
            .begin(xfm_core::Intent::Open(second.path().into()))
            .unwrap();
        first.navigation.complete(request.id, true);
        assert!(Action::Back.enabled(&first));
        assert!(!Action::Back.enabled(&second));
        let request = first.navigation.begin(xfm_core::Intent::Back).unwrap();
        first.navigation.complete(request.id, true);
        assert!(Action::Forward.enabled(&first));
        assert!(!Action::Forward.enabled(&second));
    }

    #[cfg(windows)]
    #[test]
    fn up_from_a_drive_can_return_to_this_pc() {
        let mut tab = DirectoryTab::new(1, xfm_core::COMPUTER.into());
        assert!(!Action::Up.enabled(&tab));
        let root = std::path::PathBuf::from(r"C:\");
        assert!(!Action::Up.enabled(&DirectoryTab::new(2, root.clone())));
        let request = tab.navigation.begin(xfm_core::Intent::Open(root)).unwrap();
        tab.navigation.complete(request.id, true);
        assert!(Action::Up.enabled(&tab));
    }
}
