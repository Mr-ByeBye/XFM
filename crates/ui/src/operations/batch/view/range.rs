use super::*;
use xfm_core::tr;

impl Batch {
    pub(super) fn range_bar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let scopes = [
            (BatchScope::Selected, tr("仅选中项")),
            (BatchScope::Files, tr("递归 - 仅文件")),
            (BatchScope::Both, tr("递归 - 文件和文件夹")),
            (BatchScope::Folders, tr("递归 - 仅文件夹")),
        ];
        let depth = [
            (None, tr("所有层级")),
            (Some(1), tr("仅第一层")),
            (Some(2), tr("最多 2 层")),
            (Some(3), tr("最多 3 层")),
        ];
        let scope = self.tree.scope;
        let level = self.tree.depth;
        let weak = cx.weak_entity();
        let bar = line()
            .h(px(34.))
            .px(theme::INSET)
            .border_t_1()
            .border_color(p.border)
            .child(div().text_color(p.muted).child(tr("范围")))
            .child(
                button(
                    "range",
                    scopes.iter().find(|s| s.0 == scope).map_or("", |s| s.1),
                )
                .dropdown_caret(true)
                .dropdown_menu_with_anchor(
                    gpui::Corner::TopLeft,
                    move |menu, _, _| {
                        scopes.into_iter().fold(menu, |m, (value, label)| {
                            let weak = weak.clone();
                            m.item(PopupMenuItem::new(label).checked(value == scope).on_click(
                                move |_, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.tree.scope = value;
                                        this.filter = Filter::All;
                                        this.capture(cx);
                                    });
                                },
                            ))
                        })
                    },
                ),
            );
        if scope == BatchScope::Selected {
            return bar;
        }
        let weak = cx.weak_entity();
        bar.child(
            button(
                "depth",
                depth.iter().find(|s| s.0 == level).map_or("", |s| s.1),
            )
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(gpui::Corner::TopLeft, move |menu, _, _| {
                depth.into_iter().fold(menu, |m, (value, label)| {
                    let weak = weak.clone();
                    m.item(PopupMenuItem::new(label).checked(value == level).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.tree.depth = value;
                                this.filter = Filter::All;
                                this.capture(cx);
                            });
                        },
                    ))
                })
            }),
        )
        .child(
            button("expand", tr("全部展开"))
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tree.folded.clear();
                    this.filter = Filter::All;
                    this.refilter();
                    cx.notify();
                })),
        )
        .child(
            button("fold", tr("全部折叠"))
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tree.folded = this
                        .tree
                        .nodes
                        .iter()
                        .enumerate()
                        .filter(|(_, n)| n.folder)
                        .map(|(i, _)| i)
                        .collect();
                    this.filter = Filter::All;
                    this.refilter();
                    cx.notify();
                })),
        )
        .when(self.tree.skipped > 0, |d| {
            d.child(cell().text_color(p.muted).child(xfm_core::i18n::render(
                "跳过链接或特殊项 {}",
                &[self.tree.skipped.to_string()],
            )))
        })
    }
}
