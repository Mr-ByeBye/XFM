use super::*;
use gpui_component::{WindowExt, tooltip::Tooltip};
use xfm_core::{FooterStyle, tr};
const ITEMS: [(&str, &str, &str); 5] = [
    (
        "命令面板",
        "keyboard",
        "输入命令名称, 拼音首字母或快捷键, 按 Enter 执行",
    ),
    (
        "文件标签",
        "tag",
        "右键文件或点击已有标签, 双击侧栏标签可连续标记",
    ),
    ("查找标签页", "list", "输入名称, 路径或拼音, 在两栏之间切换"),
    ("高级搜索", "search", "组合名称, 大小和日期, 保存并重用条件"),
    (
        "批量重命名",
        "batch-rename",
        "添加文件夹, 在范围中选择递归层级和改名对象",
    ),
];
impl Workspace {
    fn show_quick(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() || w.has_active_dialog(cx) {
            return;
        }
        match i {
            0 => self.command_palette(w, cx),
            1 => self.edit_selected_tags(w, cx),
            2 => self.find_tab(self.active, w, cx),
            3 => self.advanced_search(w, cx),
            4 => {
                let pane = self.file_target();
                if self.can_file_command(pane, FileCommand::BatchRename, None) {
                    self.file_command(pane, FileCommand::BatchRename, None, w, cx);
                } else if self.operations.can_rename() {
                    self.open_batch(Vec::new(), true, w, cx);
                }
            }
            _ => self.open_footer_settings(w, cx),
        }
    }

    pub(super) fn footer_buttons(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let q = &self.desktop.quick_tools;
        let mut row = div().flex().items_center().flex_none().gap(px(2.));
        for (i, (key, style, label, symbol, enabled)) in [
            ("palette", q.footer.commands, ITEMS[0].0, ITEMS[0].1, true),
            (
                "file-tags",
                q.footer.tags,
                ITEMS[1].0,
                ITEMS[1].1,
                !q.disable_tags,
            ),
            (
                "guide",
                q.footer.guide,
                "功能指引",
                "info",
                !self.privacy.active(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if style == FooterStyle::Hidden || !enabled {
                continue;
            }
            let label = tr(label);
            row = row.child(
                div()
                    .id(("footer-action", i))
                    .h(px(23.))
                    .px(px(5.))
                    .flex()
                    .gap(px(4.))
                    .items_center()
                    .cursor_pointer()
                    .rounded(theme::RADIUS)
                    .text_color(p.text)
                    .hover(move |s| s.bg(p.hover))
                    .child(icon(symbol).size(px(14.)).text_color(p.accent))
                    .when(style == FooterStyle::Labeled, |d| d.child(label))
                    .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.privacy.active()
                            || w.has_active_dialog(cx)
                            || this.close_footer_tool(key, cx)
                        {
                            return;
                        }
                        if i == 2 {
                            this.feature_guide(w, cx)
                        } else {
                            this.show_quick(i, w, cx)
                        }
                    })),
            );
        }
        row
    }
    pub(crate) fn feature_guide(&self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_active_dialog(cx) || self.privacy.active() {
            return;
        }
        let parent = w.window_handle();
        let owner = cx.weak_entity();
        let p = self.palette;
        let tags = !self.desktop.quick_tools.disable_tags;
        crate::tool_window::open(
            "guide",
            "功能指引",
            [540., 415.],
            [410., 290.],
            w,
            cx,
            move |_, cx| {
                crate::tool_window::content(
                    move |_, _| {
                        let mut list = div().flex().flex_col().gap_1();
                        for i in [1, 3, 2, 0, 4, 5] {
                            if i == 1 && !tags {
                                continue;
                            }
                            let (title, symbol, hint) = ITEMS.get(i).copied().unwrap_or((
                                "工具栏与底栏",
                                "settings",
                                "选择底栏按钮和文字显示方式",
                            ));
                            let owner = owner.clone();
                            list = list.child(
                                div()
                                    .id(("guide", i))
                                    .flex()
                                    .items_center()
                                    .p_2()
                                    .gap_2()
                                    .rounded(theme::RADIUS)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.hover))
                                    .child(icon(symbol).size(px(18.)).text_color(p.accent))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .flex_1()
                                            .child(tr(title))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(p.muted)
                                                    .child(tr(hint)),
                                            ),
                                    )
                                    .child(icon("chevron").size(px(14.)).text_color(p.muted))
                                    .on_click(move |_, w, cx| {
                                        w.remove_window();
                                        let owner = owner.clone();
                                        let _ = parent.update(cx, move |_, w, cx| {
                                            let _ = owner
                                                .update(cx, |main, cx| main.show_quick(i, w, cx));
                                        });
                                    }),
                            );
                        }
                        list
                    },
                    cx,
                )
            },
        );
    }
}
