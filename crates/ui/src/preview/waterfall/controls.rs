use super::*;
use gpui_component::tooltip::Tooltip;

#[derive(Clone, Copy)]
enum Action {
    Tree,
    Reset,
    Smaller,
    Larger,
    Reload,
    Back,
    Previous,
    Next,
    Fit,
    Original,
}

impl Preview {
    pub(crate) fn album_switch(&self) -> Option<(&'static str, &'static str)> {
        let wall = self.wall.as_ref()?;
        if wall.album.remote || wall.single.is_some() || self.inside_folder() {
            return None;
        }
        Some(if wall.tree {
            (
                if wall.fonts {
                    "缩略图"
                } else {
                    "图片瀑布流"
                },
                "view-medium",
            )
        } else {
            ("目录树", "tree")
        })
    }

    pub(crate) fn toggle_album_view(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.album_switch().is_some() {
            self.wall_action(Action::Tree, win, cx);
        }
    }

    fn wall_action(&mut self, action: Action, win: &mut Window, cx: &mut Context<Self>) {
        let Some(wall) = self.wall.as_mut() else {
            return;
        };
        self.focus.focus(win);
        match action {
            Action::Tree => {
                wall.tree = !wall.tree;
                if wall.deferred {
                    let pos = wall.bookmark();
                    self.resume.wall = Some(pos);
                    self.load(false, win, cx);
                    return;
                }
                if wall.tree {
                    wall.pause_tree(win);
                }
            }
            Action::Reset | Action::Smaller | Action::Larger => {
                let dir = match action {
                    Action::Smaller => -1,
                    Action::Larger => 1,
                    _ => 0,
                };
                let layout = &mut wall.layout;
                layout.adjust(dir, layout.width * 0.5, layout.height * 0.5);
            }
            Action::Reload => {
                self.resume.wall = Some(wall.bookmark());
                self.network.manual = wall.manual;
                self.load(false, win, cx);
            }
            Action::Back => self.back_to_wall(win, cx),
            Action::Previous => {
                self.photo_step(-1, win, cx);
            }
            Action::Next => {
                self.photo_step(1, win, cx);
            }
            Action::Fit => self.zoom_to(None, win, cx),
            Action::Original => self.zoom_to(Some(1. / win.scale_factor()), win, cx),
        }
        cx.notify();
    }
    pub(in crate::preview) fn wall_bar(
        &self,
        p: theme::Palette,
        win: &Window,
        folder_status: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        use Action::*;
        let wall = self.wall.as_ref()?;
        let total = wall.album.images.len();
        let count = if !wall.picks.set.is_empty() && wall.grid() {
            xfm_core::i18n::render("已选 {} 项", &[wall.picks.set.len().to_string()])
        } else {
            xfm_core::i18n::render(
                if wall.videos || wall.fonts {
                    "{} 项"
                } else {
                    "{} 张图片"
                },
                &[total.to_string()],
            )
        };
        let mut row = div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(2.))
            .min_w_0()
            .overflow_hidden()
            .text_size(px(12.));
        let button = |id: &'static str,
                      action: Action,
                      tip: &'static str,
                      glyph: Option<&'static str>,
                      label: String| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(theme::RADIUS)
                .cursor_pointer()
                .px(px(4.))
                .h(px(21.))
                .hover(move |s| s.bg(p.hover))
                .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
                .child(match glyph {
                    Some(g) => icon(g).size(px(14.)).into_any_element(),
                    None => label.into_any_element(),
                })
                .on_click(cx.listener(move |this, _, win, cx| this.wall_action(action, win, cx)))
        };
        let status = |text: String| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .px(px(3.))
                .text_color(p.muted)
                .child(text)
        };
        let room = f32::from(self.stage_bounds(win).size.width)
            - if self.pane.is_some() { 12. } else { 115. };
        if let Some(i) = wall.single {
            let mut info = format!("{}/{}", i + 1, total);
            if room > 300. && self.source.is_some() {
                info.push_str(&format!(
                    "   {:.0}%",
                    self.scale(win) * win.scale_factor() * 100.
                ));
            }
            if room > 274. {
                info.push_str("   ");
                info.push_str(&wall.album.images[i].name().to_string_lossy());
            }
            row = row
                .child(button(
                    "album-back",
                    Back,
                    "返回瀑布流",
                    Some("view-medium"),
                    String::new(),
                ))
                .child(button(
                    "album-prev",
                    Previous,
                    "上一张",
                    Some("tab-left"),
                    String::new(),
                ))
                .child(button(
                    "album-next",
                    Next,
                    "下一张",
                    Some("tab-right"),
                    String::new(),
                ))
                .child(status(
                    self.notice.as_ref().map_or(info, |(s, _)| (*s).to_owned()),
                ))
                .child(button(
                    "album-fit",
                    Fit,
                    "适应窗口",
                    Some("window-maximize"),
                    String::new(),
                ))
                .child(button(
                    "album-actual",
                    Original,
                    "原始大小",
                    None,
                    "1:1".into(),
                ));
        } else {
            if self.pane.is_none()
                && let Some((tip, glyph)) = self.album_switch()
            {
                row = row.child(button("album-view", Tree, tip, Some(glyph), String::new()));
            }
            let message = if let Some((notice, _)) = &self.notice {
                (*notice).to_owned()
            } else if wall.tree {
                folder_status.to_owned()
            } else if wall.stopped {
                tr("缩略图加载超时, 请重新加载").to_string()
            } else if wall.album.truncated {
                format!("{}  {}", count, tr("已达枚举上限, 仅显示部分图片"))
            } else {
                count
            };
            row = row.child(div().flex_1().min_w_0().child(status(message)));
            if wall.grid() {
                row = row
                    .child(button(
                        "album-smaller",
                        Smaller,
                        "缩小缩略图 (Ctrl+滚轮)",
                        None,
                        "-".into(),
                    ))
                    .when(room > 210., |d| {
                        d.child(button(
                            "album-zoom",
                            Reset,
                            "恢复默认尺寸",
                            None,
                            format!("{}%", wall.layout.percent()),
                        ))
                    })
                    .child(button(
                        "album-larger",
                        Larger,
                        "放大缩略图 (Ctrl+滚轮)",
                        None,
                        "+".into(),
                    ));
            }
            row = row.child(button(
                "album-reload",
                Reload,
                "重新加载图片",
                Some("refresh"),
                String::new(),
            ));
        }
        Some(row)
    }
}
