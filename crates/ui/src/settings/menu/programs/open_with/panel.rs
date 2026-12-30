use super::*;
use crate::settings::menu::programs::view::{native_icon, row, text};
use gpui_component::{
    scroll::{Scrollbar, ScrollbarShow},
    tooltip::Tooltip,
};

impl Settings {
    pub(in crate::settings::menu::programs) fn open_with_panel(
        &self,
        ws: &Workspace,
        d: &Picker,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let busy = self.catalog.programs.busy;
        let normalized = d.extensions(cx);
        let first = normalized
            .as_deref()
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or_default();
        let extension = row()
            .child(tr("扩展名"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(125.))
                    .child(Input::new(&d.extensions).small().disabled(busy)),
            )
            .child(
                Button::new("open-with-refresh")
                    .small()
                    .outline()
                    .label(tr("查询推荐"))
                    .disabled(busy || d.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_open_with(cx))),
            )
            .child(text("多项用空格分隔, 按首项推荐", p));
        let query = d.search(cx);
        let typed = PathBuf::from(d.filter.read(cx).value().trim().trim_matches('"'));
        let typed_exe = typed.is_absolute()
            && typed
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"));
        let search = row()
            .child(
                div()
                    .flex_1()
                    .min_w(px(150.))
                    .child(Input::new(&d.filter).small().disabled(busy)),
            )
            .child(
                Button::new("open-with-exe")
                    .small()
                    .outline()
                    .label(tr(if typed_exe {
                        "加入列表"
                    } else {
                        "选择 EXE"
                    }))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if typed_exe {
                            if let Some(picker) = &mut this.catalog.programs.picker {
                                picker.append_path(typed.clone(), w, cx);
                                this.catalog.programs.error = None;
                                cx.notify()
                            }
                        } else {
                            this.program_pick(false, w, cx)
                        }
                    })),
            );
        let mut list = div()
            .id("open-with-choices")
            .flex()
            .flex_col()
            .pr(px(9.))
            .max_h(px(168.))
            .overflow_y_scroll()
            .track_scroll(&d.scroll);
        let mut shown = 0;
        let mut suggested = 0;
        for (i, app) in d.entries.iter().enumerate() {
            suggested += usize::from(app.origin == Origin::Suggested);
            if !app.matches(&query) {
                continue;
            }
            shown += 1;
            let name = app.title.clone();
            let path = app.path.as_deref();
            let hint = path
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| tr("请通过 Windows 打开方式使用").to_owned());
            let source = if path.is_none() {
                tr("仅系统菜单").to_owned()
            } else {
                match app.origin {
                    Origin::Suggested => format!("{} .{}", tr("系统推荐"), d.asked),
                    Origin::Installed => tr("已安装").to_owned(),
                    Origin::Manual => tr("手动选择").to_owned(),
                }
            };
            let change = move |this: &mut Settings,
                               on: Option<bool>,
                               w: &mut Window,
                               cx: &mut Context<Settings>| {
                let state = &mut this.catalog.programs;
                if let Some(entry) = state.picker.as_mut().and_then(|d| d.entries.get_mut(i))
                    && entry.path.is_some()
                {
                    entry.checked = on.unwrap_or(!entry.checked);
                    if let Some(picker) = &state.picker {
                        picker
                            .title
                            .update(cx, |input, cx| input.set_value("", w, cx));
                    }
                    state.error = None;
                    cx.notify()
                }
            };
            let checked = app.checked;
            let enabled = !busy && !d.loading && path.is_some();
            let check = Checkbox::new(("open-with-check", i))
                .checked(checked)
                .disabled(!enabled)
                .on_click(cx.listener(move |this, on, w, cx| change(this, Some(*on), w, cx)));
            let tip = format!("{name} / {hint}");
            let info = div()
                .id(("open-with-app", i))
                .flex()
                .items_center()
                .gap(px(7.))
                .flex_1()
                .min_w_0()
                .h_full()
                .when(enabled, |v| {
                    v.cursor_pointer()
                        .on_click(cx.listener(move |this, _, w, cx| change(this, None, w, cx)))
                })
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .children(path.and_then(|program| native_icon(ws, program)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(!enabled, |s| s.text_color(p.muted))
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(hint),
                )
                .child(
                    div()
                        .text_color(if app.origin == Origin::Suggested && path.is_some() {
                            p.accent
                        } else {
                            p.muted
                        })
                        .text_size(theme::SMALL_TEXT)
                        .child(source),
                );
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(8.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .when(checked, |s| s.bg(p.header))
                    .hover(|s| s.bg(p.header))
                    .child(check)
                    .child(info),
            )
        }
        let selected = d.entries.iter().filter(|app| app.checked).count();
        let status = if d.loading {
            Some("正在识别已安装的应用...")
        } else if d.failed {
            Some("读取系统推荐失败, 仍可手动选择")
        } else if normalized.is_none() {
            Some("请检查扩展名, 例如 txt md json")
        } else if first != d.asked {
            Some("扩展名已更改, 回车更新推荐")
        } else if first.is_empty() {
            Some("适用于所有本地文件")
        } else if suggested == 0 {
            Some("此类型无系统推荐, 可从其他应用中选择")
        } else {
            None
        };
        if shown == 0 && !d.loading {
            list = list.child(text("无匹配应用, 可手动选择 EXE", p).p(px(8.)))
        }
        let list =
            div()
                .relative()
                .bg(p.canvas)
                .border_1()
                .border_color(p.border)
                .rounded(px(4.))
                .child(list)
                .when(shown > 6, |v| {
                    v.child(div().absolute().inset_0().child(
                        Scrollbar::vertical(&d.scroll).scrollbar_show(ScrollbarShow::Always),
                    ))
                });
        let modes = [Placement::Main, Placement::Secondary, Placement::Only];
        let placement = RadioGroup::horizontal("open-with-placement")
            .children(
                ["主菜单", "其他 Windows 操作", "仅在打开方式中显示"]
                    .map(|label| Radio::new(label).small().label(tr(label))),
            )
            .selected_index(modes.iter().position(|m| *m == d.placement))
            .on_click(cx.listener(move |this, i, _, cx| {
                if !this.catalog.programs.busy
                    && let Some(p) = &mut this.catalog.programs.picker
                {
                    p.placement = modes[*i];
                    cx.notify();
                }
            }));
        let footer = row()
            .child(div().flex_1())
            .child(
                Button::new("open-with-cancel")
                    .small()
                    .ghost()
                    .label(tr("取消"))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.catalog.programs = State::default();
                        cx.notify()
                    })),
            )
            .child(
                Button::new("open-with-save")
                    .small()
                    .primary()
                    .label(format!("{} ({selected})", tr("添加")))
                    .disabled(busy || d.loading || selected == 0 || normalized.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.apply_open_with(cx))),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(extension)
            .child(search)
            .when_some(status, |v, s| v.child(text(s, p)))
            .child(list)
            .when(selected == 1, |el| {
                el.child(
                    row().child(tr("菜单名称")).child(
                        div()
                            .flex_1()
                            .child(Input::new(&d.title).small().disabled(busy)),
                    ),
                )
            })
            .child(placement)
            .child(footer)
    }
}
