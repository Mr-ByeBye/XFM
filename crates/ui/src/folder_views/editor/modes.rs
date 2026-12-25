use super::*;
const ZOOM: [u16; 14] = [
    50, 60, 70, 80, 90, 100, 110, 120, 130, 150, 200, 300, 400, 500,
];
fn zooms(mode: Display) -> impl Iterator<Item = u16> {
    ZOOM.into_iter()
        .filter(move |&n| mode.at_percent(n).zoom_percent().unwrap_or(100) == u32::from(n))
}
fn examples(mode: Display, p: theme::Palette) -> Div {
    let edge = px(mode.icon_size().min(94.));
    let preset = mode.preset();
    let photos = preset == Display::Photos;
    let lines = mode.details() || preset == Display::List;
    let mut body = div()
        .flex()
        .bg(p.canvas)
        .p_3()
        .gap_2()
        .when(lines, |d| d.flex_col())
        .when(!lines, |d| d.flex_wrap());
    for (i, (glyph, title)) in [
        ("folder", tr("文档")),
        ("image", "Lake.jpg"),
        ("document", "Report.pdf"),
    ]
    .into_iter()
    .enumerate()
    {
        if photos {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(if i == 1 { edge * 1.5 } else { edge })
                    .h(edge)
                    .bg(p.selected)
                    .rounded_sm()
                    .child(icon("image").size(edge * 0.5)),
            );
            continue;
        }
        let mut cell = row().child(icon(glyph).size(edge));
        if mode.stacked() {
            cell = cell.flex_col().w(px(112.))
        }
        if preset == Display::Tiles {
            cell = cell.child(
                stack().gap_1().child(title).child(
                    div()
                        .text_color(p.muted)
                        .text_size(theme::SMALL_TEXT)
                        .child(["-", "1.6 MB", "280 KB"][i]),
                ),
            )
        } else {
            cell = cell.child(title)
        }
        if mode.details() {
            cell = cell
                .child(div().flex_1())
                .child(
                    div()
                        .w(px(92.))
                        .text_color(p.muted)
                        .child(["-", "1.6 MB", "280 KB"][i]),
                )
                .child(
                    div()
                        .w(px(110.))
                        .text_color(p.muted)
                        .child(["2026-12-24", "2026-12-23", "2026-12-22"][i]),
                );
        }
        body = body.child(cell);
    }
    body
}
impl Form {
    pub(super) fn mode_page(&self, p: theme::Palette, cx: &Context<Self>) -> Div {
        let mode = Display::restored(&self.rule.view);
        let modes = Display::MODES.into_iter().chain([Display::Photos]);
        let (glyph, name) = mode.item();
        let choose = row().child(icon(glyph).size(px(18.))).child(self.menu(
            "mode-key",
            name.into(),
            modes.map(|m| m.item().1.to_owned()).collect(),
            |f, i, _, _| {
                let selected = Display::MODES.get(i).copied().unwrap_or(Display::Photos);
                if selected != Display::restored(&f.rule.view).preset()
                    && let Some((m, s)) = selected.saved()
                {
                    f.rule.view.mode = m;
                    f.rule.view.icon_size = s;
                }
            },
            cx,
        ));
        let percent = format!("{}%", mode.zoom_percent().unwrap_or(100));
        let zoom = row()
            .child(
                btn("reset-scale", tr("恢复默认"))
                    .ghost()
                    .disabled(mode == mode.preset())
                    .on_click(cx.listener(|f, _, _, cx| {
                        f.rule.view.icon_size = 0;
                        cx.notify()
                    })),
            )
            .child(self.menu(
                "zoom-percent",
                percent,
                zooms(mode).map(|n| format!("{n}%")).collect(),
                |f, i, _, _| {
                    let mode = Display::restored(&f.rule.view);
                    if let Some(percent) = zooms(mode).nth(i)
                        && let Some((_, size)) = mode.at_percent(percent).saved()
                    {
                        f.rule.view.icon_size = size
                    }
                },
                cx,
            ));
        let mut layout = section(p, "显示方式")
            .child(setting_row(tr("视图模式"), "", p, choose))
            .child(divider(p))
            .child(setting_row(
                tr("缩放"),
                format!("{} px", mode.icon_size()),
                p,
                zoom,
            ));
        if mode.preset() == Display::Photos {
            let labels = ["月", "年", "日", "不分组"];
            layout = layout.child(divider(p)).child(setting_row(
                tr("照片流分组"),
                "",
                p,
                self.menu(
                    "photos-group",
                    tr(labels[usize::from(self.rule.view.photo_group.min(3))]).into(),
                    labels.map(|s| tr(s).to_owned()).to_vec(),
                    |f, i, _, _| f.rule.view.photo_group = i as u8,
                    cx,
                ),
            ));
        }
        stack()
            .child(layout)
            .child(section(p, "布局示意").child(examples(mode, p)))
    }
}

#[test]
fn every_mode_has_one_default_zoom_and_only_valid_percentages() {
    for m in Display::MODES.into_iter().chain([Display::Photos]) {
        assert_eq!(zooms(m).filter(|&n| n == 100).count(), 1);
        for n in zooms(m) {
            assert_eq!(m.at_percent(n).zoom_percent().unwrap_or(100), u32::from(n));
        }
    }
}
