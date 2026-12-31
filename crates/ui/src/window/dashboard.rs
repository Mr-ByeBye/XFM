//! 首页仅复用已有记录, 渲染时不探测磁盘或远程连接
use super::*;
use gpui_component::{
    menu::{ContextMenuExt, PopupMenu},
    tooltip::Tooltip,
};
use xfm_core::{
    DashboardPreferences, FolderPair, HomePath, HomeSection as Section, HomeTarget, tr,
};
mod pairs;
pub(crate) fn title(section: Section) -> &'static str {
    tr(match section {
        Section::Pairs => "常用目录组合",
        Section::Workspaces => "工作区",
        Section::Directories => "最近访问的目录",
        Section::Files => "最近文件",
        Section::Places => "常用位置",
    })
}
fn toggle(v: &mut Vec<Section>, s: Section) {
    if v.contains(&s) {
        v.retain(|a| *a != s)
    } else {
        v.push(s)
    }
}
fn item(
    owner: &gpui::WeakEntity<Workspace>,
    label: impl Into<gpui::SharedString>,
    checked: bool,
    change: impl Fn(&mut DashboardPreferences) + 'static,
) -> PopupMenuItem {
    let owner = owner.clone();
    PopupMenuItem::new(label)
        .checked(checked)
        .on_click(move |_, w, cx| {
            let _ = owner.update(cx, |ws, cx| {
                if !ws.privacy.active() {
                    change(&mut ws.desktop.dashboard);
                    ws.remember(w);
                    cx.notify()
                }
            });
        })
}
fn section_menu(
    mut m: PopupMenu,
    owner: &gpui::WeakEntity<Workspace>,
    s: Section,
    limit: usize,
) -> PopupMenu {
    for (label, delta) in [("上移", -1), ("下移", 1)] {
        m = m.item(item(owner, tr(label), false, move |h| {
            h.move_section(s, delta);
        }));
    }
    m = m
        .item(item(owner, tr("隐藏"), false, move |h| {
            toggle(&mut h.hidden, s)
        }))
        .separator();
    for count in DashboardPreferences::LIMITS {
        m = m.item(item(
            owner,
            xfm_core::i18n::render("显示 {} 项", &[count.to_string()]),
            limit == count,
            move |h| h.limits[s as usize] = count,
        ))
    }
    m
}
fn cell(width: f32, min: f32, max: usize) -> gpui::Pixels {
    let area = (width - 38.).max(80.);
    px((area + 8.) / ((area + 8.) / min).floor().clamp(1., max as f32) - 8.)
}
fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}
fn add(id: &'static str, label: &'static str) -> Button {
    Button::new(id).small().ghost().child(
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(icon("plus").size(px(15.)))
            .child(tr(label)),
    )
}
fn grid() -> Div {
    div().flex().flex_wrap().gap(px(8.)).flex_none()
}
// 首页使用已有记录构造图标键, 不在界面线程读取文件属性
fn recent_entry(file: &xfm_core::FileUse) -> xfm_core::Entry {
    xfm_core::Entry {
        details: Default::default(),
        path: file.path.clone(),
        label: file.path.file_name().map_or_else(
            || xfm_core::EntryLabel::custom(Default::default(), None),
            |_| Default::default(),
        ),
        kind: xfm_core::Kind::File,
        symlink: false,
        hidden: false,
        size: file.size,
        modified: None,
    }
}
impl Workspace {
    pub(super) fn dashboard(
        &self,
        id: PaneId,
        width: f32,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.palette;
        let h = &self.desktop.dashboard;
        let mut body = div()
            .id(("dashboard", id.index()))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(14.))
            .pb(px(12.))
            .overflow_y_scroll();

        for s in h.sections().into_iter().filter(|s| {
            h.is_visible(*s) && (*s != Section::Files || self.desktop.view.remember_files)
        }) {
            let i = s as usize;
            let limit = h.limits[i].clamp(1, 32);
            let closed = h.collapsed.contains(&s);
            let owner = cx.weak_entity();
            let mut header = div()
                .flex()
                .items_center()
                .gap_2()
                .mt_1()
                .h(px(36.))
                .flex_none()
                .child(
                    div()
                        .id(("home-heading", i))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_2()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(
                            icon(if closed { "chevron" } else { "down" })
                                .size(px(15.))
                                .text_color(p.accent),
                        )
                        .child(title(s))
                        .on_click(cx.listener(move |ws, _, w, cx| {
                            if !ws.privacy.active() {
                                toggle(&mut ws.desktop.dashboard.collapsed, s);
                                ws.remember(w);
                                cx.notify()
                            }
                        })),
                );
            header = header.child(div().flex_1().h(px(1.)).bg(p.border));
            if s == Section::Workspaces {
                header = header.child(
                    tool("home-manage", "settings", Some(tr("管理工作区")))
                        .on_click(cx.listener(|ws, _, w, cx| ws.manage_workspaces(w, cx))),
                )
            }
            if s == Section::Files {
                let filter = h.suffix.clone();
                let target = owner.clone();
                let recent = self.marks.recent.clone();
                let exclusions = h.exclusions.clone();
                header = header
                    .child(
                        Button::new(("home-filter", id.index()))
                            .small()
                            .ghost()
                            .compact()
                            .child(icon("filter").size(px(16.)))
                            .selected(filter.is_some())
                            .when_some(filter.clone(), |b, f| {
                                b.label(if f.is_empty() {
                                    tr("无后缀").to_string()
                                } else {
                                    f
                                })
                            })
                            .dropdown_menu(move |mut m, _, _| {
                                let mut choices = std::collections::BTreeSet::new();
                                for entry in recent.iter() {
                                    if !exclusions.as_ref().is_some_and(|list| {
                                        entry.path.extension().is_some_and(|ext| list.contains(ext))
                                    }) {
                                        choices.insert(extension(&entry.path));
                                    }
                                }
                                m = m.item(item(&target, tr("全部"), filter.is_none(), |h| {
                                    h.suffix = None
                                }));
                                for ext in choices {
                                    let label = if ext.is_empty() {
                                        tr("无后缀").to_owned()
                                    } else {
                                        format!(".{ext}")
                                    };
                                    m = m.item(item(
                                        &target,
                                        label,
                                        filter.as_ref() == Some(&ext),
                                        move |h| h.suffix = Some(ext.clone()),
                                    ));
                                }
                                m.scrollable(true).max_h(px(320.))
                            }),
                    )
                    .child(
                        tool(
                            "home-record",
                            "settings",
                            Some(tr("启用最近使用的文件列表")),
                        )
                        .on_click(cx.listener(|ws, _, w, cx| ws.open_usage_settings(w, cx))),
                    );
            }
            header = header.child(
                tool(("home-options", i), "menu-more", None)
                    .dropdown_menu(move |m, _, _| section_menu(m, &owner, s, limit)),
            );
            body = body.child(header);
            if closed {
                continue;
            }
            body = body.child(match s {
                Section::Pairs => self.pair_grid(width, limit, cx),
                Section::Workspaces => {
                    let mut row = grid();
                    for (i, space) in self.workspaces.saved.iter().take(limit).enumerate() {
                        let name = space.name.clone();
                        row = row.child(
                            div()
                                .id(("home-ws", i))
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .h(px(32.))
                                .w(cell(width, 265., 3))
                                .border_l_1()
                                .border_color(p.border)
                                .cursor_pointer()
                                .hover(|d| d.bg(p.hover))
                                .child(icon("workspace-new").size(px(19.)).text_color(p.accent))
                                .child(div().truncate().child(name.clone()))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(p.muted)
                                        .truncate()
                                        .child(super::workspaces::description(&space.layout)),
                                )
                                .on_click(cx.listener(move |ws, _, w, cx| {
                                    if ws.workspaces.saved.get(i).is_some_and(|s| s.name == name) {
                                        ws.switch_workspace(Some(i), w, cx)
                                    }
                                })),
                        );
                    }
                    row.child(
                        add("home-workspace-new", "新建工作区")
                            .on_click(cx.listener(|ws, _, w, cx| ws.new_workspace(w, cx))),
                    )
                }
                Section::Directories => self.home_dirs(id, width, limit, cx),
                Section::Files => self.home_files(id, width, limit, cx),
                Section::Places => self.home_places(id, width, limit, cx),
            });
        }
        body
    }
    fn home_places(&self, id: PaneId, width: f32, limit: usize, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let columns = ((width - 24.) / 152.).floor().clamp(1., 6.) as usize;
        let mut destinations = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for item in self
            .favorites
            .items()
            .iter()
            .filter(|i| !self.item_hidden("favorite", &i.path))
            .take(12)
        {
            if seen.insert(item.path.clone()) {
                destinations.push((
                    item.path.clone(),
                    item.name.clone(),
                    if item.file { "file" } else { "star" },
                    item.file,
                ));
            }
        }
        for place in self
            .browser
            .places
            .iter()
            .filter(|item| item.kind != xfm_platform::PlaceKind::Volume)
        {
            if !self
                .hidden_common_places
                .iter()
                .any(|k| Some(k.as_str()) == crate::sidebar::preference_key(place.kind))
                && seen.insert(place.path.clone())
            {
                let (symbol, title) = crate::sidebar::place_label(place);
                destinations.push((place.path.clone(), title, symbol, false));
            }
        }
        let mut grid = div().flex().flex_wrap().gap(px(6.));
        for (i, (path, name, symbol, file)) in destinations.into_iter().take(limit).enumerate() {
            let hint = path.display().to_string();
            grid = grid.child(
                div()
                    .id(("dashboard-place", i))
                    .w(px(((width - 28.) / columns as f32 - 7.).max(76.)))
                    .h(px(35.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .bg(p.header)
                    .rounded(theme::RADIUS)
                    .hover(|d| d.bg(p.hover))
                    .cursor_pointer()
                    .child(icon(symbol).size(px(16.)).text_color(p.accent))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                    .on_click(cx.listener(move |ws, _, w, cx| {
                        if ws.privacy.active() {
                            return;
                        }
                        ws.activate_pane(id, w, cx);
                        if file {
                            ws.open_entry(id, path.clone(), w, cx);
                        } else {
                            ws.navigate(id, path.clone(), w, cx);
                        }
                    })),
            );
        }

        grid
    }
    fn empty_history(&self) -> Div {
        div()
            .px_2()
            .text_color(self.palette.muted)
            .child(if self.desktop.view.remember_files {
                tr("暂无记录")
            } else {
                tr("记录已关闭, 可在首页设置中开启")
            })
    }
    fn home_dirs(&self, id: PaneId, width: f32, limit: usize, cx: &Context<Self>) -> Div {
        let h = &self.desktop.dashboard;
        let p = self.palette;
        let mut rows = grid();
        let mut seen = std::collections::HashSet::new();
        for (i, v) in h
            .pins
            .iter()
            .chain(h.visits.iter().filter(|_| h.remember_dirs))
            .filter(|v| seen.insert(&v.0))
            .take(limit)
            .enumerate()
        {
            let path = v.0.clone();
            let pin = h.pins.contains(v);
            let dest = path.clone();
            let owner = cx.weak_entity();
            let full = path.display().to_string();
            let name = path
                .file_name()
                .map_or_else(|| full.clone(), |n| n.to_string_lossy().into_owned());
            rows = rows.child(
                div()
                    .id(("home-dir", i))
                    .flex()
                    .gap_2()
                    .px_2()
                    .items_center()
                    .w(cell(width, 205., 4))
                    .h(px(47.))
                    .cursor_pointer()
                    .hover(|d| d.bg(p.hover))
                    .child(icon("folder").size(px(24.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(name))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(p.muted)
                                    .child(full.clone()),
                            ),
                    )
                    .when(pin, |d| {
                        d.child(icon("pushpin").size(px(14.)).text_color(p.accent))
                    })
                    .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                    .on_click(cx.listener(move |ws, _, w, cx| {
                        if !ws.privacy.active() {
                            ws.navigate(id, dest.clone(), w, cx)
                        }
                    }))
                    .context_menu(move |m, _, _| {
                        let a = path.clone();
                        let b = path.clone();
                        m.item(item(
                            &owner,
                            tr(if pin {
                                "取消固定"
                            } else {
                                "固定到首页"
                            }),
                            false,
                            move |h| {
                                h.pins.retain(|x| x.0 != a);
                                if !pin {
                                    h.pins.insert(0, HomePath(a.clone()));
                                    h.pins.truncate(32)
                                }
                            },
                        ))
                        .item(item(
                            &owner,
                            tr("从首页移除"),
                            false,
                            move |h| {
                                h.visits.retain(|x| x.0 != b);
                                h.pins.retain(|x| x.0 != b)
                            },
                        ))
                    }),
            );
        }
        if seen.is_empty() {
            return div().px_2().text_color(p.muted).child(tr("暂无记录"));
        }
        rows
    }
    fn home_recent(&self, limit: usize) -> impl Iterator<Item = &xfm_core::FileUse> {
        let h = &self.desktop.dashboard;
        self.marks
            .recent
            .iter()
            .filter(move |e| {
                !h.excluded(&e.path) && h.suffix.as_ref().is_none_or(|s| extension(&e.path) == *s)
            })
            .take(limit)
    }
    pub(super) fn load_home_icons(&mut self, w: &Window, cx: &mut Context<Self>) {
        let h = &self.desktop.dashboard;
        if !self.desktop.view.remember_files
            || self.marks.recent.is_empty()
            || !h.is_visible(Section::Files)
            || h.collapsed.contains(&Section::Files)
            || !(xfm_core::is_dashboard(self.pane(self.active).tab().path())
                || (self.dual
                    && xfm_core::is_dashboard(self.pane(self.active.other()).tab().path())))
        {
            return;
        }
        let keys = self
            .home_recent(h.limits[Section::Files as usize].clamp(1, 32))
            .filter_map(|f| self.file_icon_key(&recent_entry(f)))
            .collect::<Vec<_>>();
        if !keys.is_empty() {
            self.load_shell_icons(keys, w, cx)
        }
    }
    fn home_files(&self, id: PaneId, width: f32, limit: usize, cx: &Context<Self>) -> Div {
        let p = self.palette;
        if !self.desktop.view.remember_files || self.marks.recent.is_empty() {
            return self.empty_history();
        }
        let row = move |name: String,
                        folder: String,
                        date: String,
                        size: String,
                        symbol: Option<gpui::AnyElement>| {
            div()
                .flex()
                .items_center()
                .h(px(29.))
                .px_2()
                .gap_2()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
                        .when_some(symbol, |d, s| d.child(s))
                        .child(div().truncate().child(name)),
                )
                .when(width > 520., |d| {
                    d.child(
                        div()
                            .w(px(width * 0.29))
                            .truncate()
                            .text_color(p.muted)
                            .child(folder),
                    )
                })
                .when(width > 670., |d| {
                    d.child(div().w(px(150.)).truncate().child(date))
                })
                .when(width > 340., |d| {
                    d.child(div().w(px(85.)).text_right().child(size))
                })
        };
        let mut table = div()
            .flex_none()
            .child(div().flex().pr(px(32.)).bg(p.header).child(row(
                tr("名称").into(),
                tr("所在位置").into(),
                tr("上次打开").into(),
                tr("大小").into(),
                None,
            )));
        let mut found = false;
        for (i, entry) in self.home_recent(limit).enumerate() {
            found = true;
            let path = entry.path.clone();
            let file = path.clone();
            let hint = path.display().to_string();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let folder = path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let date = entry
                .last_opened
                .and_then(file_list::modified_text)
                .unwrap_or_else(|| "-".into());
            let size = entry
                .size
                .map(xfm_core::format_size)
                .unwrap_or_else(|| "-".into());
            table = table.child(
                div()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .hover(|d| d.bg(p.hover))
                    .child(
                        row(
                            name,
                            folder,
                            date,
                            size,
                            Some({
                                let info = recent_entry(entry);
                                let native = self
                                    .file_icon_key(&info)
                                    .and_then(|key| self.shell_icons.get(&key));
                                file_list::entry_icon(&info, p, native, 16.)
                            }),
                        )
                        .id(("recent-item", i))
                        .cursor_pointer()
                        .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                        .on_click(cx.listener(move |ws, _, w, cx| {
                            if !ws.privacy.active() {
                                ws.open_entry(id, path.clone(), w, cx)
                            }
                        })),
                    )
                    .child(
                        tool(("recent-locate", i), "folder", Some(tr("打开所在文件夹"))).on_click(
                            cx.listener(move |ws, _, w, cx| {
                                if !ws.privacy.active() {
                                    ws.activate_pane(id, w, cx);
                                    ws.open_target(
                                        xfm_platform::ExternalTarget::Reveal(file.clone()),
                                        w,
                                        cx,
                                    )
                                }
                            }),
                        ),
                    ),
            );
        }
        table.when(!found, |d| d.child(tr("没有匹配的文件")))
    }
}
