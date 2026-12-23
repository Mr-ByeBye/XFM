use super::*;
use crate::window::dashboard::title;
use gpui_component::checkbox::Checkbox;
use xfm_core::{DashboardPreferences, HomeSection, tr};

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Visible(HomeSection, bool),
    Fold(HomeSection, bool),
    Move(HomeSection, isize),
    Limit(HomeSection, usize),
    Remember(bool),
    Exclusive(bool),
}
impl Edit {
    pub(super) fn apply(self, h: &mut DashboardPreferences) {
        fn set(list: &mut Vec<HomeSection>, s: HomeSection, enabled: bool) {
            list.retain(|v| *v != s);
            if enabled {
                list.push(s)
            }
        }
        match self {
            Self::Visible(s, v) => set(&mut h.hidden, s, !v),
            Self::Fold(s, v) => set(&mut h.collapsed, s, v),
            Self::Move(s, delta) => h.move_section(s, delta),
            Self::Limit(s, n) => h.limits[s as usize] = n,

            Self::Exclusive(v) => h.exclusive = v,
            Self::Remember(v) => {
                h.remember_dirs = v;
                if !v {
                    h.visits.clear()
                }
            }
        }
    }
}
fn option(
    owner: &WeakEntity<Settings>,
    label: impl Into<SharedString>,
    checked: bool,
    edit: Edit,
) -> PopupMenuItem {
    let owner = owner.clone();
    PopupMenuItem::new(label)
        .checked(checked)
        .on_click(move |_, w, cx| {
            let _ = owner.update(cx, |this, cx| this.apply(Change::Dashboard(edit), w, cx));
        })
}
impl Settings {
    pub(super) fn dashboard_settings(
        &self,
        main: &Workspace,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let h = &main.desktop.dashboard;
        let page = div().child(self.section(Group::HomeMain, p, cx, || {
            div()
                .child(setting_row(
                    tr("启用首页"),
                    tr("关闭后隐藏入口, 已打开的首页切换到主目录, 保留布局和固定项"),
                    p,
                    Switch::new("enable-dashboard")
                        .small()
                        .checked(h.enabled)
                        .on_click(cx.listener(|this, v, w, cx| {
                            this.apply(Change::DashboardEnabled(*v), w, cx)
                        })),
                ))
                .child(divider(p))
                .child(child_setting(
                    tr("首页独占显示"),
                    tr("双栏时占满文件区域, 离开后恢复原布局"),
                    p,
                    Switch::new("dashboard-exclusive")
                        .small()
                        .checked(h.exclusive)
                        .disabled(!h.enabled)
                        .on_click(cx.listener(|this, v, w, cx| {
                            this.apply(Change::Dashboard(Edit::Exclusive(*v)), w, cx)
                        })),
                ))
        }));
        if !h.enabled {
            return page.when(!self.nav.shows(Group::HomeMain), |d| {
                d.child(setting_row(
                    tr("启用首页"),
                    tr("开启后可调整首页设置"),
                    p,
                    Switch::new("enable-dashboard-search")
                        .small()
                        .checked(false)
                        .on_click(cx.listener(|this, v, w, cx| {
                            this.apply(Change::DashboardEnabled(*v), w, cx)
                        })),
                ))
            });
        }
        page.child(self.section(Group::HomeLayout, p, cx, || {
            let mut list = div().child(
                div()
                    .p(theme::INSET)
                    .text_size(theme::SMALL_TEXT)
                    .text_color(p.muted)
                    .child(tr("开关控制分区显示, 用箭头调整顺序, 隐藏分区不会删除内容")),
            );
            let order = h.sections();
            for (pos, s) in order.iter().copied().enumerate() {
                let i = s as usize;
                let glyph = match s {
                    HomeSection::Pairs => "dual",
                    HomeSection::Workspaces => "columns",
                    HomeSection::Directories => "folder",
                    HomeSection::Files => "file",
                    HomeSection::Places => "star",
                };
                let reason = match s {
                    HomeSection::Directories if !h.remember_dirs => Some(tr("请先开启目录记录")),
                    HomeSection::Files if !main.desktop.view.remember_files => {
                        Some(tr("请先开启文件记录"))
                    }
                    _ => None,
                };
                let available = reason.is_none();
                let visible = available && h.is_visible(s);
                let n = h.limits[i].clamp(1, 32);
                let count = |n: usize| xfm_core::i18n::render("显示 {} 项", &[n.to_string()]);
                let owner = cx.weak_entity();
                let moves = [
                    ("up", "上移", -1, pos == 0),
                    ("move-down", "下移", 1, pos + 1 == order.len()),
                ];
                let controls = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new(("home-count", i))
                            .small()
                            .outline()
                            .label(count(n))
                            .child(icon("down").size(px(13.)))
                            .disabled(!visible)
                            .dropdown_menu(move |mut m, _, _| {
                                for value in DashboardPreferences::LIMITS {
                                    m = m.item(option(
                                        &owner,
                                        count(value),
                                        n == value,
                                        Edit::Limit(s, value),
                                    ))
                                }
                                m
                            }),
                    )
                    .child(
                        Checkbox::new(("home-fold", i))
                            .label(tr("折叠"))
                            .checked(h.collapsed.contains(&s))
                            .disabled(!visible)
                            .on_click(cx.listener(move |this, v, w, cx| {
                                this.apply(Change::Dashboard(Edit::Fold(s, *v)), w, cx)
                            })),
                    )
                    .children(moves.map(|(glyph, label, delta, disabled)| {
                        Button::new((glyph, i))
                            .small()
                            .ghost()
                            .child(icon(glyph))
                            .tooltip(tr(label))
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.apply(Change::Dashboard(Edit::Move(s, delta)), w, cx)
                            }))
                    }))
                    .child(
                        Switch::new(("home-visible", i))
                            .small()
                            .checked(visible)
                            .disabled(!available)
                            .on_click(cx.listener(move |this, v, w, cx| {
                                this.apply(Change::Dashboard(Edit::Visible(s, *v)), w, cx)
                            })),
                    );
                list = list.child(divider(p)).child(
                    div()
                        .px(theme::INSET)
                        .py(theme::GAP)
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(!visible, |d| d.text_color(p.muted))
                                .child(icon(glyph).size(px(16.)).text_color(if visible {
                                    p.accent
                                } else {
                                    p.muted
                                }))
                                .flex_wrap()
                                .child(title(s))
                                .when_some(reason, |d, reason| {
                                    d.child(
                                        div()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_size(theme::SMALL_TEXT)
                                            .text_color(p.muted)
                                            .child(reason),
                                    )
                                }),
                        )
                        .child(controls),
                );
            }
            list
        }))
        .child(self.section(Group::HomeHistory, p, cx, || {
            div()
                .child(setting_row(
                    tr("启用最近访问的目录列表"),
                    tr("仅在本地记录最近 32 个目录, 关闭时清空记录并保留固定项"),
                    p,
                    Switch::new("remember-dirs")
                        .small()
                        .checked(h.remember_dirs)
                        .on_click(cx.listener(|this, v, w, cx| {
                            this.apply(Change::Dashboard(Edit::Remember(*v)), w, cx)
                        })),
                ))
                .child(divider(p))
                .child(self.view_switch(
                    tr("启用最近使用的文件列表"),
                    tr("仅在本地记录最近打开的 256 个文件, 关闭时清空当前记录"),
                    visibility::OptionKey::RememberFiles,
                    main.desktop.view.remember_files,
                    p,
                    cx,
                ))
                .child(divider(p))
                .child(self.recent_exclusions.exclusions_row(p))
        }))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::HomePath;
    #[test]
    fn layout_reset_preserves_user_content_and_history() {
        let mut h = DashboardPreferences::default();
        let s = HomeSection::Directories;
        Edit::Move(s, -1).apply(&mut h);
        Edit::Limit(s, 24).apply(&mut h);
        Edit::Visible(s, false).apply(&mut h);
        Edit::Fold(s, true).apply(&mut h);
        Edit::Remember(true).apply(&mut h);
        h.visit(std::env::temp_dir());
        h.pins.push(HomePath(std::env::temp_dir()));
        assert_eq!(h.sections()[1], s);
        assert!(h.hidden.contains(&s) && h.collapsed.contains(&s));
        assert_eq!(h.limits[s as usize], 24);
        h.reset_layout();
        assert_eq!(h.sections(), HomeSection::ALL);
        assert!(h.hidden.is_empty() && h.collapsed.is_empty());
        assert!(h.remember_dirs);
        assert_eq!(h.visits.len(), 1);
        Edit::Remember(false).apply(&mut h);
        assert!(h.visits.is_empty());
        assert!(!h.is_visible(s));
        Edit::Remember(true).apply(&mut h);
        assert!(h.is_visible(s));
        Edit::Visible(s, false).apply(&mut h);
        Edit::Remember(false).apply(&mut h);
        Edit::Remember(true).apply(&mut h);
        assert!(!h.is_visible(s));
        assert_eq!(h.pins.len(), 1);
    }
}
