use gpui::{Context, Div, FontWeight, div, prelude::*, px};
use gpui_component::{
    menu::{ContextMenuExt, PopupMenuItem},
    tooltip::Tooltip,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
};
use xfm_platform::PlaceKind;

use crate::{
    context_menu,
    icons::icon,
    tab::path_title,
    theme::{self, Palette},
    window::{ResizeDrag, Workspace, tool},
};

impl Workspace {
    pub(crate) fn sidebar_right(&self) -> bool {
        self.desktop.sidebar_right
    }
}

#[derive(Default)]
pub(crate) struct Volumes {
    pub(crate) usb: HashMap<PathBuf, Option<String>>,
    #[cfg(windows)]
    pub(crate) unlock: HashMap<PathBuf, xfm_platform::UnlockHint>,
    values: HashMap<PathBuf, xfm_platform::VolumeSpace>,
    started: Option<std::time::Instant>,
    running: HashSet<PathBuf>,
    pending: VecDeque<PathBuf>,
    generation: u64,
}

impl Volumes {
    pub(crate) fn mounts_changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.started = None;
        self.pending.clear();
        self.values.clear();
        self.usb.clear();
        #[cfg(windows)]
        self.unlock.clear();
    }

    // 单个断线盘不占用其他盘的刷新机会, 同一卷的上次请求未返回时不重复派发
    fn next_root(&mut self) -> Option<PathBuf> {
        if self.running.len() >= 4 {
            return None;
        }
        while let Some(path) = self.pending.pop_front() {
            if self.running.insert(path.clone()) {
                return Some(path);
            }
        }
        None
    }
}

impl Workspace {
    pub(crate) fn refresh_space(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_hidden("volumes") || self.desktop.view.collapsed_sidebar.contains("volumes")
        {
            return;
        }
        let volumes = &self.browser.volumes;
        if !self.sidebar_visible
            || !self.desktop.show_capacity
            || self.browser.loading_places
            || !volumes.pending.is_empty()
            || volumes
                .started
                .is_some_and(|time| time.elapsed().as_secs() < 5)
        {
            return;
        }
        let roots = self
            .browser
            .places
            .iter()
            .filter(|item| {
                item.kind == PlaceKind::Volume && !self.item_hidden("volume", &item.path)
            })
            .filter(|place| !volumes.running.contains(&place.path))
            .map(|place| place.path.clone())
            .collect();
        let volumes = &mut self.browser.volumes;
        volumes.started = Some(std::time::Instant::now());
        volumes.pending = roots;
        self.load_volume_space(cx);
    }

    fn load_volume_space(&mut self, cx: &mut Context<Self>) {
        while let Some(path) = self.browser.volumes.next_root() {
            let generation = self.browser.volumes.generation;
            let platform = self.browser.platform.clone();
            let probe = !self.browser.volumes.usb.contains_key(&path);
            let task = cx.background_spawn(async move {
                #[cfg(not(windows))]
                let space = platform.volume_space(&path);
                #[cfg(windows)]
                let (space, hint) = platform.volume_status(&path);
                #[cfg(windows)]
                let usb = (probe.then(|| platform.usb_token(&path)), hint);
                #[cfg(not(windows))]
                let usb = (probe.then(|| platform.usb_token(&path)), ());
                (path, space, usb)
            });
            cx.spawn(async move |weak, cx| {
                let (path, space, _usb) = task.await;
                let _ = weak.update(cx, |this, cx| {
                    let volumes = &mut this.browser.volumes;
                    volumes.running.remove(&path);
                    if generation == volumes.generation
                        && let Some(token) = _usb.0
                    {
                        volumes.usb.insert(path.clone(), token);
                    }
                    if generation != volumes.generation {
                        // 旧卷可能已被同名新卷代替
                        volumes.started = None;
                        this.load_volume_space(cx);
                        this.refresh_space(cx);
                        return;
                    }
                    #[cfg(windows)]
                    if _usb.1 == xfm_platform::UnlockHint::None {
                        volumes.unlock.remove(&path);
                    } else {
                        volumes.unlock.insert(path.clone(), _usb.1);
                    }
                    if let Some(space) = space {
                        volumes.values.insert(path, space);
                    } else {
                        volumes.values.remove(&path);
                    }
                    this.load_volume_space(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

const VOLUME_HEADING: &str = "volume-heading";

fn capacity_switch(used: bool, p: Palette, cx: &Context<Workspace>) -> gpui::Stateful<Div> {
    let label = if used {
        xfm_core::tr("已用")
    } else {
        xfm_core::tr("剩余")
    };
    div()
        .id("space-mode")
        .whitespace_nowrap()
        .relative()
        .flex()
        .flex_none()
        .h_full()
        .items_center()
        .pr(px(4.))
        .font_weight(FontWeight::NORMAL)
        .cursor_default()
        // GPUI 在布局时确定字色. 悬停只改变两层的可见性, 保持标题和点击范围不动
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_color(p.accent)
                .opacity(0.)
                .group_hover(VOLUME_HEADING, |d| d.opacity(1.))
                .child(icon("swap").size(px(14.)).text_color(p.accent))
                .child(label),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_end()
                .items_center()
                .pr(px(4.))
                .text_color(p.muted)
                .group_hover(VOLUME_HEADING, |d| d.opacity(0.))
                .child(label),
        )
        .on_click(cx.listener(|this, _, window, cx| {
            let view = &mut this.desktop.view;
            view.capacity_used = !view.capacity_used;
            this.remember(window);
            cx.notify();
        }))
}

fn capacity_text(
    available: u64,
    total: u64,
    show_total: bool,
    opts: &xfm_core::ViewOptions,
) -> String {
    use crate::file_list::format_size;
    if total == 0 || available > total {
        return "-".into();
    }
    let bytes = if opts.capacity_used {
        total - available
    } else {
        available
    };
    if opts.capacity_percent {
        format!("{:.1}%", 100. * bytes as f64 / total as f64)
    } else if show_total {
        format!("{} / {}", format_size(bytes), format_size(total))
    } else {
        format_size(bytes)
    }
}

#[test]
fn capacity_labels_follow_usage_and_handle_missing_totals() {
    let mut view = xfm_core::ViewOptions {
        capacity_percent: true,
        ..Default::default()
    };
    assert_eq!(capacity_text(25, 100, false, &view), "25.0%");
    view.capacity_used = true;
    assert_eq!(capacity_text(25, 100, true, &view), "75.0%");
    assert_eq!(capacity_text(0, 0, true, &view), "-");
    assert_eq!(capacity_text(200, 100, false, &view), "-");
    view.capacity_percent = false;
    assert_eq!(capacity_text(25, 100, true, &view), "75 B / 100 B");
    assert_eq!(capacity_text(25, 100, false, &view), "75 B");
    view.capacity_used = false;
    assert_eq!(capacity_text(25, 100, false, &view), "25 B");
}

fn capacity_row(
    item: Div,
    row: usize,
    space: xfm_platform::VolumeSpace,
    p: Palette,
    width: f32,
    compact: bool,
    opts: &xfm_core::ViewOptions,
) -> Div {
    use gpui::{Animation, AnimationExt, relative};
    let used = space.total.saturating_sub(space.available) as f64 / space.total.max(1) as f64;
    let low = used >= 0.9;
    let color = if low { p.error } else { p.accent };
    let inline = opts.drive_one_line
        && !compact
        && width
            >= if opts.capacity_total == Some(true) && !opts.capacity_percent {
                174.
            } else {
                156.
            };
    let inside = opts.capacity_inside || inline;
    let wide = !compact && width >= 198.;
    let total = opts.capacity_total.unwrap_or(wide);
    let mut caption = capacity_text(space.available, space.total, total, opts);
    let available_width = width
        - if inline {
            82.
        } else if wide {
            53.
        } else {
            28.
        };
    if total && caption.contains('/') && caption.len() as f32 * 6. > available_width {
        // 窄栏优先合并重复单位, 不截断数值
        if let Some((left, right)) = caption.split_once(" / ")
            && let Some((number, unit)) = left.rsplit_once(' ')
            && right.rsplit_once(' ').is_some_and(|(_, u)| u == unit)
        {
            caption = format!("{number}/{right}");
        }
        if caption.len() as f32 * 6. > available_width {
            caption = caption.replace(' ', "");
        }
        if caption.len() as f32 * 5.5 > available_width && opts.capacity_total != Some(true) {
            caption = capacity_text(space.available, space.total, false, opts);
        }
    }
    let meter = div()
        .relative()
        .w_full()
        .h(px(if inside { 18. } else { 6. }))
        .bg(p.border)
        .rounded(px(3.))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .bg(if inside { color.opacity(0.35) } else { color })
                .with_animation(
                    ("space-meter", row),
                    Animation::new(std::time::Duration::from_millis(240)),
                    move |bar, t| bar.w(relative(used as f32 * t)),
                ),
        );
    // 数字相对于整条居中, 不跟随已用比例和进场动画偏移
    let label = div()
        .font(theme::numeric_font())
        .text_size(if caption.len() as f32 * 6. > available_width {
            px(10.)
        } else {
            theme::SMALL_TEXT
        })
        .whitespace_nowrap()
        .child(caption);
    let details = if inside {
        div().child(
            meter.child(
                label
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.text),
            ),
        )
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(meter)
            .child(label.text_color(if low { p.error } else { p.muted }))
    };
    if inline {
        return item.child(details.flex_1().min_w(px(available_width)));
    }
    item.h_auto()
        .py(px(5.))
        .flex_wrap()
        .gap_y(px(3.))
        .child(details.w_full().when(wide, |details| details.pl(px(25.))))
}

pub(crate) mod layout;
mod storage;
pub(crate) use storage::network_mounts;

pub(crate) const GROUPS: &[(&str, &str)] = &[
    ("favorites", "收藏夹"),
    ("common", "常用目录"),
    ("tags", "文件标签"),
    ("cloud", "云盘"),
    #[cfg(windows)]
    ("portable", "便携设备"),
    ("network", "网络存储"),
    ("volumes", "磁盘与位置"),
];

pub(crate) fn place_label(place: &xfm_platform::Place) -> (&'static str, String) {
    match place.kind {
        PlaceKind::Home => ("home", xfm_core::tr("主目录").into()),
        PlaceKind::Desktop => ("desktop", xfm_core::tr("桌面").into()),
        PlaceKind::Documents => (
            "file",
            if cfg!(target_os = "macos") {
                xfm_core::tr("文稿")
            } else {
                xfm_core::tr("文档")
            }
            .into(),
        ),
        PlaceKind::Downloads => ("download", xfm_core::tr("下载").into()),
        PlaceKind::Pictures => ("image", xfm_core::tr("图片").into()),
        PlaceKind::Applications => ("application", xfm_core::tr("应用程序").into()),
        PlaceKind::Volume => (
            "disk",
            place.volume_name.clone().unwrap_or_else(|| {
                if place.path == std::path::Path::new("/") {
                    xfm_core::tr("启动磁盘").into()
                } else {
                    path_title(&place.path)
                }
            }),
        ),
    }
}
pub(crate) fn sidebar_key(kind: &str, path: &std::path::Path) -> String {
    use std::fmt::Write;
    // 以原生路径区分同名收藏项, 不依赖列表顺序或有损字符串
    let mut key = format!("{kind}:");
    for byte in path.as_os_str().as_encoded_bytes() {
        let _ = write!(key, "{byte:02x}");
    }
    key
}
impl Workspace {
    fn sidebar_hidden(&self, _key: &str) -> bool {
        self.desktop.view.hidden_sidebar.contains(_key)
    }
    pub(crate) fn item_hidden(&self, _kind: &str, _path: &std::path::Path) -> bool {
        !self.desktop.view.hidden_sidebar.is_empty()
            && self.sidebar_hidden(&sidebar_key(_kind, _path))
    }
}
// 上方至少保留一个分组标题, 驿站保留标题,一条双行记录和底部操作区
const MIN_NAV: gpui::Pixels = px(38.);
pub(crate) const MIN_STATION: gpui::Pixels = px(148.);

pub(super) fn resized_station_height(total: gpui::Pixels, from_bottom: gpui::Pixels) -> u16 {
    let max = (total - MIN_NAV - theme::DIVIDER).max(MIN_STATION);
    f32::from(from_bottom - theme::DIVIDER * 0.5)
        .clamp(MIN_STATION.into(), max.into())
        .round() as u16
}

pub fn render(workspace: &Workspace, width: f32, cx: &mut Context<Workspace>) -> Div {
    #[cfg(windows)]
    let allow_tips = !workspace.menus.showing_drive_menu();
    #[cfg(not(windows))]
    let allow_tips = true;
    let opts = &workspace.desktop.view;
    let tips = allow_tips && opts.sidebar_layout.tips;
    workspace.marks.targets.borrow_mut().clear();
    let p = workspace.palette;
    let current = workspace.pane(workspace.active).tab().path();
    let network_group = workspace.desktop.view.network_group_visible();
    let groups = GROUPS
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, (key, _))| {
            if *key == "network" && !network_group {
                return false;
            }
            if *key == "cloud" && workspace.browser.clouds.rows.is_empty() {
                return false;
            }
            #[cfg(windows)]
            if *key == "portable" {
                return !workspace.browser.portable.is_empty() && !workspace.sidebar_hidden(key);
            }
            !workspace.sidebar_hidden(key)
        })
        .map(|(group, (key, title))| {
            let columns = opts.sidebar_columns(key, width, workspace.desktop.show_capacity);
            if key == "tags" {
                return workspace.tag_sidebar(columns, cx).into_any_element();
            }
            let title = xfm_core::tr(title);
            let collapsed = workspace.desktop.view.collapsed_sidebar.contains(key);
            let show_switch = key == "volumes" && workspace.desktop.show_capacity;
            let dual = columns > 1 && key == "volumes";
            let entries = workspace
                .browser
                .places
                .iter()
                .enumerate()
                .filter(|(_, place)| {
                    if key == "volumes" && storage::visible_cloud(workspace, &place.path) {
                        return false;
                    }
                    (place.kind != PlaceKind::Volume
                        || !workspace.item_hidden("volume", &place.path))
                        && !workspace
                            .hidden_common_places
                            .iter()
                            .any(|key| Some(key.as_str()) == preference_key(place.kind))
                        && key
                            == match place.kind {
                                PlaceKind::Volume => "volumes",
                                _ => "common",
                            }
                })
                .map(|(row, place)| {
                    let (symbol, label) = place_label(place);
                    let location = if place.kind == PlaceKind::Home {
                        workspace.home().to_path_buf()
                    } else {
                        place.path.clone()
                    };
                    let selected = current == location;
                    let item = location_row(symbol, label.clone(), selected, p)
                        .when(columns > 1 && !dual, layout::compact);
                    let mut tip = location.display().to_string();
                    let item = match workspace.browser.volumes.values.get(&location) {
                        Some(&space)
                            if place.kind == PlaceKind::Volume
                                && workspace.desktop.show_capacity =>
                        {
                            tip = xfm_core::i18n::render(
                                "{}  已用 {}, 剩余 {}, 共 {}",
                                &[
                                    tip.to_string(),
                                    crate::file_list::format_size(
                                        space.total.saturating_sub(space.available),
                                    )
                                    .to_string(),
                                    crate::file_list::format_size(space.available).to_string(),
                                    crate::file_list::format_size(space.total).to_string(),
                                ],
                            );
                            capacity_row(
                                item,
                                row,
                                space,
                                p,
                                width / columns as f32,
                                dual,
                                &workspace.desktop.view,
                            )
                        }
                        _ => item,
                    };
                    if tips && place.kind != PlaceKind::Volume {
                        tip = format!("{label}\n{tip}");
                    }
                    let item = item
                        .id(("navigation", row))
                        .when(
                            allow_tips && (tips || place.kind == PlaceKind::Volume),
                            |item| {
                                item.tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(tip.clone())
                                        .build(window, cx)
                                })
                            },
                        )
                        .on_click(cx.listener(move |workspace, _, window, cx| {
                            workspace.navigate(workspace.active, location.clone(), window, cx);
                        }));
                    if let Some(key) = preference_key(place.kind) {
                        let view = cx.weak_entity();
                        item.context_menu(move |menu, _, _| {
                            let view = view.clone();
                            menu.item(PopupMenuItem::new(xfm_core::tr("从常用目录移除")).on_click(
                                move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        if !this
                                            .hidden_common_places
                                            .iter()
                                            .any(|saved| saved == key)
                                        {
                                            this.hidden_common_places.push(key.into());
                                            this.remember(window);
                                            cx.notify();
                                        }
                                    });
                                },
                            ))
                        })
                        .into_any_element()
                    } else {
                        #[cfg(windows)]
                        let item = {
                            let path = place.path.clone();
                            item.on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |ws, event, w, cx| {
                                    ws.sidebar_drive_menu(&path, event, w, cx);
                                }),
                            )
                            .into_any_element()
                        };
                        #[cfg(target_os = "macos")]
                        let item = {
                            let path = place.path.clone();
                            let usb = workspace.browser.volumes.usb.get(&path).cloned().flatten();
                            let owner = cx.weak_entity();
                            item.context_menu(move |mut menu, _, _| {
                                if let Some(token) = usb.clone() {
                                    menu = menu.item(Workspace::eject_item(
                                        owner.clone(),
                                        path.clone(),
                                        token,
                                    ));
                                }
                                for (title, op) in [
                                    ("属性", crate::inspector::Tool::FileDetails),
                                    ("空间分析", crate::inspector::Tool::AnalyzeSpace),
                                ] {
                                    let view = owner.clone();
                                    let path = path.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(xfm_core::tr(title)).on_click(
                                            move |_, w, cx| {
                                                let _ = view.update(cx, |this, cx| {
                                                    this.show_inspector(
                                                        op,
                                                        Some(vec![path.clone()]),
                                                        w,
                                                        cx,
                                                    )
                                                });
                                            },
                                        ),
                                    );
                                }
                                let view = owner.clone();
                                menu.item(PopupMenuItem::new(xfm_core::tr("刷新")).on_click(
                                    move |_, _, cx| {
                                        let _ = view.update(cx, |ws, cx| {
                                            ws.browser.volumes.mounts_changed();
                                            ws.refresh_space(cx)
                                        });
                                    },
                                ))
                            })
                            .into_any_element()
                        };
                        item.into_any_element()
                    }
                });
            let favorites = workspace.favorites.items();
            let favorite_count = favorites.len();
            let favorite_rows = favorites
                .iter()
                .enumerate()
                .filter(|(_, item)| group == 0 && !workspace.item_hidden("favorite", &item.path))
                .map(|(index, favorite)| {
                    let path = favorite.path.clone();
                    let file = favorite.file;
                    let menu_path = path.clone();
                    let view = cx.weak_entity();
                    let tip = format!("{}\n{}", favorite.name, path.display());
                    let ghost = favorite.name.clone();
                    let target = path.clone();
                    let favorite = location_row(
                        if file { "file" } else { "star" },
                        favorite.name.clone(),
                        current == path,
                        p,
                    )
                    .when(columns > 1, layout::compact)
                    .id(("favorite", index))
                    .when(tips, |d| {
                        d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    })
                    .on_drag(layout::FavoriteDrag(path.clone()), move |_, _, _, cx| {
                        cx.new(|_| layout::FavoriteGhost(ghost.clone(), p))
                    })
                    .drag_over::<layout::FavoriteDrag>(move |s, _, _, _| s.bg(p.selected))
                    .on_drop(cx.listener(move |ws, drag: &layout::FavoriteDrag, w, cx| {
                        if ws.favorites.move_to(&drag.0, &target) {
                            ws.remember(w);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |workspace, _, window, cx| {
                        if file {
                            workspace.open_entry(workspace.active, path.clone(), window, cx);
                        } else {
                            workspace.navigate(workspace.active, path.clone(), window, cx);
                        }
                    }))
                    .context_menu(move |menu, _, _| {
                        context_menu::favorite_menu(
                            menu,
                            &menu_path,
                            index,
                            favorite_count,
                            view.clone(),
                        )
                    });
                    layout::cell(columns, favorite).id(("favorite-menu-host", index))
                });
            div()
                .id(("sidebar-section", group))
                .pb(px(if collapsed { 2. } else { 10. }))
                .child(
                    div()
                        .px(theme::GAP)
                        .h(theme::ROW)
                        .when(show_switch, |heading| heading.group(VOLUME_HEADING))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(theme::BODY_TEXT)
                        .text_color(p.muted)
                        .child(layout::heading(
                            div()
                                .id(("sidebar-group", group))
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .gap(theme::GAP)
                                .items_center()
                                .cursor_pointer()
                                .hover(move |d| d.text_color(p.accent))
                                .child(
                                    crate::icons::icon(if collapsed { "chevron" } else { "down" })
                                        .size(px(14.)),
                                )
                                .child(
                                    div()
                                        .id(("sidebar-heading", group))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .min_w_0()
                                        .truncate()
                                        .child(title),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let groups = &mut this.desktop.view.collapsed_sidebar;
                                    if !groups.remove(key) {
                                        groups.insert(key.into());
                                    } else if key == "volumes" {
                                        this.refresh_space(cx);
                                    }
                                    this.remember(window);
                                    cx.notify();
                                })),
                            key,
                            workspace,
                            cx,
                        ))
                        .when(key == "cloud", |heading| {
                            heading.child(
                                tool("add-cloud", "plus", Some(xfm_core::tr("添加云盘"))).on_click(
                                    cx.listener(|ws, _, w, cx| ws.edit_cloud(None, w, cx)),
                                ),
                            )
                        })
                        .when(
                            (key == "network" || (key == "volumes" && !network_group))
                                && !workspace.sidebar_hidden("network"),
                            |heading| {
                                heading.child(
                                    tool(
                                        "network-locations",
                                        "database",
                                        Some(xfm_core::tr("网络位置")),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, w, cx| this.sidebar_network_home(w, cx),
                                    )),
                                )
                            },
                        )
                        .when(show_switch, |heading| {
                            heading.child(capacity_switch(
                                workspace.desktop.view.capacity_used,
                                p,
                                cx,
                            ))
                        })
                        .when(group == 0, |heading| {
                            heading.child(
                                tool(
                                    "favorite-current",
                                    "plus",
                                    Some(xfm_core::tr("收藏当前目录")),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        let tab = this.pane(this.active).tab();
                                        if tab.listing.is_some() {
                                            this.add_favorite(tab.path().to_path_buf(), window, cx);
                                        }
                                    },
                                )),
                            )
                        })
                        .when(
                            group == 1 && !workspace.hidden_common_places.is_empty(),
                            |heading| {
                                heading.child(
                                    tool(
                                        "restore-common",
                                        "refresh",
                                        Some(xfm_core::tr("恢复全部常用目录")),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.hidden_common_places.clear();
                                            this.remember(window);
                                            cx.notify();
                                        },
                                    )),
                                )
                            },
                        ),
                )
                .when(!collapsed, |rows| {
                    let rows = rows.when(key == "network", |rows| {
                        rows.child(storage::render_connections(workspace, columns, tips, cx))
                    });
                    let rows = rows.when(key == "cloud", |rows| {
                        rows.children(
                            workspace
                                .browser
                                .clouds
                                .rows
                                .iter()
                                .enumerate()
                                .filter(|(_, row)| !workspace.item_hidden("cloud", &row.path))
                                .map(|(index, row)| {
                                    let owner = cx.weak_entity();
                                    let item = row.clone();
                                    let edit = item.clone();
                                    let label = if row.offline {
                                        format!("{} ({})", row.label, xfm_core::tr("不可用"))
                                    } else {
                                        row.label.clone()
                                    };
                                    let tip = format!(
                                        "{}\n{}",
                                        row.path.display(),
                                        xfm_core::tr("文件更改可能同步到其他设备")
                                    );
                                    location_with_icon(
                                        workspace.browser.clouds.glyph(row, 16.),
                                        label,
                                        current == row.path,
                                        p,
                                    )
                                    .id(("cloud-root", index))
                                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                    .on_click(cx.listener(move |ws, _, w, cx| {
                                        ws.open_cloud(item.clone(), false, w, cx)
                                    }))
                                    .context_menu(
                                        move |menu, _, _| {
                                            Workspace::cloud_actions(menu, &owner, edit.clone())
                                        },
                                    )
                                }),
                        )
                    });
                    // 优先展示无盘符设备, 避免磁盘较多时入口落到文件驿站的分隔线下方
                    #[cfg(windows)]
                    let rows = rows.when(key == "portable", |d| {
                        d.child(portable_devices(workspace, cx))
                    });
                    let grid = layout::grid(columns).when(key == "common", |rows| {
                        rows.children(
                            SYSTEM_PLACES
                                .into_iter()
                                .filter(|(key, _, _)| {
                                    (*key != "dashboard" || workspace.desktop.dashboard.enabled)
                                        && !workspace.hidden_common_places.iter().any(|s| s == key)
                                })
                                .map(|(key, symbol, title)| {
                                    let home = key == "dashboard";
                                    let bin = key == "recycle-bin";
                                    let view = cx.weak_entity();
                                    let selected = if home {
                                        xfm_core::is_dashboard(current)
                                    } else if bin {
                                        xfm_core::is_bin(current)
                                    } else {
                                        xfm_core::is_computer(current)
                                    };
                                    layout::cell(
                                        columns,
                                        location_row(
                                            symbol,
                                            xfm_core::tr(title).into(),
                                            selected,
                                            p,
                                        )
                                        .when(columns > 1, layout::compact)
                                        .id(("system-place", if home { 2 } else { bin as usize }))
                                        .when(tips, |d| {
                                            d.tooltip(move |w, cx| {
                                                Tooltip::new(xfm_core::tr(title)).build(w, cx)
                                            })
                                        })
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            if home {
                                                this.open_virtual_place(xfm_core::DASHBOARD, w, cx)
                                            } else {
                                                this.open_place(bin, w, cx)
                                            }
                                        }))
                                        .context_menu(
                                            move |menu, _, _| {
                                                let view = view.clone();
                                                menu.item(
                                                    PopupMenuItem::new(xfm_core::tr(
                                                        "从常用目录移除",
                                                    ))
                                                    .on_click(move |_, w, cx| {
                                                        let _ = view.update(cx, |this, cx| {
                                                            if !this
                                                                .hidden_common_places
                                                                .iter()
                                                                .any(|old| old == key)
                                                            {
                                                                this.hidden_common_places
                                                                    .push(key.into());
                                                                this.remember(w);
                                                                cx.notify()
                                                            }
                                                        });
                                                    }),
                                                )
                                            },
                                        ),
                                    )
                                    .id(key)
                                }),
                        )
                    });
                    rows.child(
                        grid.children(
                            entries.enumerate().map(|(i, item)| {
                                layout::cell(columns, item).id(("sidebar-place", i))
                            }),
                        )
                        .children(favorite_rows),
                    )
                })
                .into_any_element()
        });
    let station = workspace.collection_in_sidebar();
    let manual = station && workspace.desktop.view.station_height.is_some();
    div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .min_h_0()
        .flex_shrink_0()
        .bg(p.sidebar)
        .when(station, |d| {
            let bounds = workspace.sidebar_bounds.clone();
            d.relative().child(
                gpui::canvas(move |area, _, _| bounds.set(Some(area)), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
        })
        .child(
            div()
                .id("sidebar-scroll")
                .w_full()
                .min_h_0()
                .when(!station, |d| d.flex_1())
                .when(manual, |d| d.flex_1().min_h(MIN_NAV))
                .when(station && !manual, |d| {
                    d.max_h(gpui::relative(
                        if !workspace.desktop.quick_tools.disable_tags
                            && !workspace.desktop.view.hidden_sidebar.contains("tags")
                            && workspace.marks.has_tags()
                        {
                            0.72
                        } else {
                            0.58
                        },
                    ))
                })
                .overflow_y_scroll()
                .pt(px(12.))
                .when(workspace.browser.loading_places, |sidebar| {
                    sidebar.child(
                        div()
                            .px(theme::INSET)
                            .text_color(p.muted)
                            .child(xfm_core::tr("正在读取系统位置")),
                    )
                })
                .children(groups),
        )
        .when(station, |d| {
            d.child(workspace.resize_handle(ResizeDrag::Station, "station-divider", p.border, cx))
        })
        .when(station, |d| d.child(workspace.station_sidebar(width, cx)))
}

#[cfg(windows)]
pub(crate) fn portable_label(name: &str, id: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case(id) {
        xfm_core::tr("便携设备").into()
    } else {
        name.replace(['\r', '\n', '\t'], " ")
    }
}

// 独立于磁盘网格, 紧凑双列模式也显示完整设备名
#[cfg(windows)]
fn portable_devices(workspace: &Workspace, cx: &Context<Workspace>) -> Div {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let p = workspace.palette;
    div().pb(px(3.)).children(
        workspace
            .browser
            .portable
            .iter()
            .filter(|device| !workspace.item_hidden("portable", std::path::Path::new(&device.id)))
            .map(|device| {
                let name = portable_label(&device.name, &device.id);
                let tip = format!(
                    "{} - {name}\n{}",
                    xfm_core::tr("便携设备"),
                    xfm_core::tr("在 XFM 中浏览设备")
                );
                let id = device.id.clone();
                // 热插拔会改变行号,按设备区分点击状态,避免误打开接替原位置的设备.
                let mut key = DefaultHasher::new();
                id.hash(&mut key);
                let selected = workspace
                    .pane(workspace.active)
                    .tab()
                    .device()
                    .is_some_and(|page| page.id() == id);
                location_row("tablet", name, selected, p)
                    .id(("portable-device", key.finish()))
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, w, cx| {
                        if event.click_count() == 1 {
                            this.open_portable_device(id.clone(), w, cx);
                        }
                        cx.stop_propagation();
                    }))
            }),
    )
}

#[cfg(target_os = "macos")]
pub(crate) const SYSTEM_PLACES: [(&str, &str, &str); 2] = [
    ("dashboard", "dashboard", "首页"),
    ("recycle-bin", "trash", "废纸篓"),
];
#[cfg(windows)]
pub(crate) const SYSTEM_PLACES: [(&str, &str, &str); 3] = [
    ("dashboard", "dashboard", "首页"),
    ("computer", "desktop", "此电脑"),
    ("recycle-bin", "trash", "回收站"),
];
pub(crate) fn preference_key(kind: PlaceKind) -> Option<&'static str> {
    match kind {
        PlaceKind::Home => Some("home"),
        PlaceKind::Desktop => Some("desktop"),
        PlaceKind::Documents => Some("documents"),
        PlaceKind::Downloads => Some("downloads"),
        PlaceKind::Pictures => Some("pictures"),
        PlaceKind::Applications => Some("applications"),
        PlaceKind::Volume => None,
    }
}

fn location_row(symbol: &'static str, label: String, selected: bool, p: Palette) -> Div {
    location_with_icon(
        icon(symbol).text_color(if selected { p.accent } else { p.muted }),
        label,
        selected,
        p,
    )
}
fn location_with_icon(glyph: impl IntoElement, label: String, selected: bool, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(9.))
        .h(theme::ROW)
        .px(px(9.))
        .mx(px(5.))
        .rounded(theme::RADIUS)
        .cursor_pointer()
        .when(selected, |row| {
            row.bg(p.selected)
                .text_color(p.accent)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!selected, |row| row.hover(|style| style.bg(p.hover)))
        .child(glyph)
        .child(div().min_w_0().truncate().child(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn portable_labels_show_the_friendly_name_only() {
        let id = r"\\?\usb#example";
        assert_eq!(portable_label("拯救者平板 Y700", id), "拯救者平板 Y700");
        assert_eq!(portable_label(" \t", id), xfm_core::tr("便携设备"));
        assert_eq!(
            portable_label(&id.to_uppercase(), id),
            xfm_core::tr("便携设备")
        );
    }

    #[test]
    fn station_divider_leaves_room_for_navigation_and_station_controls() {
        let height = |bottom| resized_station_height(px(640.), px(bottom));
        assert_eq!(height(203.), 200);
        assert_eq!(height(363.), 360);
        assert_eq!(height(-10.), 148);
        assert_eq!(height(700.), 596);
        assert_eq!(resized_station_height(px(110.), px(20.)), 148);
    }

    #[test]
    fn stalled_volume_does_not_serialize_or_duplicate_capacity_requests() {
        let mut volumes = Volumes::default();
        volumes
            .pending
            .extend(["slow", "slow", "b", "c", "d", "e"].map(PathBuf::from));
        for expected in ["slow", "b", "c", "d"] {
            assert_eq!(volumes.next_root(), Some(PathBuf::from(expected)));
        }
        assert!(volumes.next_root().is_none());
        volumes.running.remove(&PathBuf::from("b"));
        assert_eq!(volumes.next_root(), Some(PathBuf::from("e")));
        assert!(volumes.running.contains(&PathBuf::from("slow")));
        assert!(volumes.next_root().is_none());
    }

    #[test]
    fn mounted_name_does_not_change_navigation_path() {
        let mut place = xfm_platform::Place {
            drive_kind: None,
            kind: PlaceKind::Volume,
            path: "/".into(),
            volume_name: Some("工作卷".into()),
        };
        assert_eq!(place_label(&place).1, "工作卷");
        assert_eq!(place.path, std::path::Path::new("/"));
        place.volume_name = None;
        assert_eq!(place_label(&place).1, "启动磁盘");
    }
}
