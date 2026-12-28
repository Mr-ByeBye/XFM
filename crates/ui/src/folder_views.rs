//! 普通目录共享路径规则, 搜索结果和虚拟页面保持各自的视图
use crate::{
    display::Display,
    file_list::column_label,
    theme,
    window::{PaneId, Workspace},
};
use gpui::{App, Context, Div, WeakEntity, Window, div, prelude::*, px};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use xfm_core::{
    DetailColumn, DirectoryView, FolderOrder, FolderRule, SortKey, SortKey::*, ViewScope, tr,
};
mod editor;
pub(crate) use editor::Form;
mod order;
pub(crate) use order::detected_view;

const PRESETS: &[(&str, &[SortKey])] = &[
    ("常规", &[Name, Size, Kind, Modified]),
    ("下载", &[Name, Size, Extension, Modified, Created]),
    #[cfg(target_os = "macos")]
    ("程序", &[Name, Extension, Size, Modified, Created]),
    #[cfg(windows)]
    (
        "程序",
        &[Name, Product, ProductVersion, Company, Signer, Size],
    ),
    ("文档", &[Name, Title, Author, Pages, Modified, Size]),
    #[cfg(target_os = "macos")]
    (
        "音乐",
        &[Name, Duration, AudioCodec, Bitrate, SampleRate, Channels],
    ),
    #[cfg(windows)]
    ("音乐", &[Name, Artist, Album, Track, Duration, Bitrate]),
    (
        "视频",
        &[Name, Dimensions, Duration, VideoCodec, Fps, Hdr, Size],
    ),
    #[cfg(target_os = "macos")]
    ("图片", &[Name, Dimensions, Aspect, Modified, Size]),
    #[cfg(windows)]
    ("图片", &[Name, Dimensions, Aspect, Taken, Size]),
    #[cfg(target_os = "macos")]
    ("摄影", &[Name, Width, Height, AspectGroup, Size, Created]),
    #[cfg(windows)]
    ("摄影", &[Name, Camera, Lens, Iso, Aperture, Shutter, Taken]),
    ("压缩包", &[Name, Size, Unpacked, Ratio, Modified]),
    ("存储分析", &[Name, Size, SizeBar, Allocated, FileCount]),
    ("校验值", &[Name, Size, Crc32, Md5, Sha256]),
    (
        "开发",
        &[Name, GitStatus, Extension, Size, Modified, RelativePath],
    ),
];
pub(crate) fn upgrade_preset_tags(prefs: &mut xfm_core::FolderViews) {
    if prefs.tag_column_migrated {
        return;
    }
    for r in &mut prefs.rules {
        // 旧版预设和手动隐藏共用 false, 只修复仍匹配内置预设的规则
        if r.options.tag_column == Some(false)
            && !r.label.is_empty()
            && PRESETS.iter().any(|&(title, keys)| {
                (r.label == title || r.label == tr(title))
                    && r.view
                        .columns
                        .iter()
                        .map(|c| c.key)
                        .eq(keys.iter().copied())
            })
        {
            r.options.tag_column = None;
        }
    }
    prefs.tag_column_migrated = true;
}

fn preset(r: &mut FolderRule, i: usize, full: bool) {
    let (name, keys) = PRESETS[i];
    r.label = tr(name).to_owned();
    r.options.tag_column = None;
    r.options.align.clear();
    r.view.columns = keys
        .iter()
        .map(|&key| DetailColumn { key, width: None })
        .collect();
    if full {
        r.options = Default::default();
        let v = &mut r.view;
        v.mode = 0;
        v.icon_size = 0;
        v.photo_group = 0;
        v.extra = Default::default();
        (v.key, v.descending) = match i {
            1 => {
                v.extra.folders = FolderOrder::Mixed;
                (Modified, true)
            }
            9 => (Size, true),
            11 => (Extension, false),
            _ => (Name, false),
        };
        if i == 4 {
            v.extra.then[0] = Some((Extension, false))
        }
    }
}

impl Workspace {
    pub(crate) fn folder_eligible(&self, id: PaneId) -> bool {
        let t = self.pane(id).tab();
        id != PaneId::Results
            && !t.search.active()
            && !t.virtual_location()
            && t.path().is_absolute()
            && t.navigation.pending().is_none()
    }
    pub(crate) fn capture_folder(&self, id: PaneId) -> FolderRule {
        let t = self.pane(id).tab();
        let (mode, icon_size) = t.base_display().saved().unwrap_or_default();
        let old = self.desktop.view.folders.rule(t.path());
        FolderRule {
            view: DirectoryView {
                path: t.path().into(),
                mode,
                icon_size,
                photo_group: t.photo_group,
                key: t.sort.key,
                descending: t.sort.descending,
                extra: t.sort.extra,
                columns: self.configured_columns(id),
            },
            scope: ViewScope::Here,
            label: old.map(|r| r.label.clone()).unwrap_or_default(),
            options: old.map(|r| r.options.clone()).unwrap_or_default(),
        }
    }
    pub(crate) fn install_folder(
        &mut self,
        id: PaneId,
        r: FolderRule,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.folder_eligible(id) || self.pane(id).tab().path() != r.view.path {
            return;
        }
        self.commit_folders(self.desktop.view.folders.clone(), Some(r), w, cx);
    }
    fn commit_folders(
        &mut self,
        mut next: xfm_core::FolderViews,
        apply: Option<FolderRule>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = apply.as_ref().map(|r| r.view.path.clone());
        if let Some(r) = apply {
            self.desktop
                .view
                .directory_views
                .retain(|v| v.path != r.view.path);
            if r.scope == ViewScope::Tree {
                next.rules
                    .retain(|v| v.scope != ViewScope::Here || v.view.path != r.view.path);
            }
            next.save(r);
        }
        let old = std::mem::replace(&mut self.desktop.view.folders, next);
        self.refresh_folders(path.as_deref(), Some(&old), w, cx)
    }
    pub(crate) fn refresh_folders(
        &mut self,
        path: Option<&std::path::Path>,
        old: Option<&xfm_core::FolderViews>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (i, id) in [PaneId::Left, PaneId::Right].into_iter().enumerate() {
            let mut refresh = false;
            let pane = &mut self.panes[i];
            for (index, t) in pane.tabs.iter_mut().enumerate() {
                if t.virtual_location()
                    || t.search.active()
                    || t.navigation.pending().is_some()
                    || !t.path().is_absolute()
                {
                    continue;
                }
                if path != Some(t.path())
                    && old.is_none_or(|prev| {
                        prev.rule(t.path()) == self.desktop.view.folders.rule(t.path())
                    })
                {
                    continue;
                }
                let v = self.desktop.view.directory_view(t.path());
                t.sort.key = v.map_or(Name, |v| v.key);
                t.sort.descending = v.is_some_and(|v| v.descending);
                t.sort.extra = v.map(|v| v.extra).unwrap_or_default();
                t.photo_group = v.map_or(0, |v| v.photo_group.min(3));
                let mode = v.map(Display::restored).unwrap_or_default();
                if !t.tree_active() && !t.columns_active() {
                    t.update_display(mode);
                }
                t.zoom_wheel = Default::default();
                if index == pane.current {
                    refresh = true
                }
            }
            if refresh {
                pane.column_scroll.set_offset(Default::default());
                self.change_view(id, w, cx);
            }
        }
        self.remember(w);
        cx.notify();
    }
    pub(crate) fn save_zoom(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.pane(id).tab().virtual_location() {
            self.store_directory_view(id, None);
            self.remember(w);
            return;
        }
        if !self.folder_eligible(id) {
            return;
        }
        let rule = self.capture_folder(id);
        let prefs = &mut self.desktop.view;
        prefs.directory_views.retain(|v| v.path != rule.view.path);
        prefs.folders.save(rule);
        self.remember(w);
        cx.notify();
    }
    fn apply_preset(
        &mut self,
        id: PaneId,
        i: usize,
        full: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.folder_eligible(id) {
            return;
        }
        let mut r = self.capture_folder(id);
        preset(&mut r, i, full);
        self.install_folder(id, r, w, cx);
    }
}

pub(crate) fn shortcuts(mut menu: PopupMenu, view: WeakEntity<Workspace>, id: PaneId) -> PopupMenu {
    let owner = view.clone();
    menu =
        menu.separator().item(
            PopupMenuItem::new(tr("列头设置...")).on_click(move |_, w, cx| {
                let _ = owner.update(cx, |ws, cx| ws.folder_editor(id, 0, w, cx));
            }),
        );
    for (label, save) in [("重置缩放", false), ("永久保存缩放", true)] {
        let owner = view.clone();
        menu = menu.item(PopupMenuItem::new(tr(label)).on_click(move |_, w, cx| {
            let _ = owner.update(cx, |ws, cx| {
                if save {
                    ws.save_zoom(id, w, cx)
                } else {
                    ws.reset_zoom(id, w, cx)
                }
            });
        }));
    }
    menu
}

// 只限制新选择, 读取已有视图时保留跨平台保存的列和顺序
pub(crate) fn portable_column(key: SortKey) -> bool {
    !key.metadata()
        || matches!(
            key,
            LinkTarget
                | Links
                | Allocated
                | AllocatedBytes
                | AllocatedKib
                | AllocatedBar
                | Unpacked
                | Ratio
                | Title
                | Subject
                | Author
                | Category
                | LastAuthor
                | Saved
                | DocCreated
                | Comment
                | Keywords
                | Creator
                | Company
                | Pages
                | EditTime
                | Dimensions
                | Width
                | Height
                | Aspect
                | AspectGroup
                | Duration
                | VideoCodec
                | AudioCodec
                | Fourcc
                | Fps
                | VideoRate
                | VideoDepth
                | Hdr
                | ColorSpace
                | Channels
                | SampleRate
                | AudioDepth
                | Bitrate
                | AllLang
                | VideoLang
                | AudioLang
                | SubtitleLang
                | VideoStreams
                | AudioStreams
                | SubtitleStreams
        )
}

fn column_groups() -> &'static [&'static str] {
    static GROUPS: std::sync::LazyLock<Vec<&str>> = std::sync::LazyLock::new(|| {
        xfm_core::COLUMN_GROUPS
            .iter()
            .copied()
            .filter(|g| column_choices(g, "", true).next().is_some())
            .collect()
    });
    &GROUPS
}

pub(crate) fn column_choices<'a>(
    group: &'a str,
    query: &'a str,
    tags: bool,
) -> impl Iterator<Item = SortKey> + 'a {
    xfm_core::FIELDS
        .iter()
        .filter_map(move |&(key, category, _, prop)| {
            if cfg!(target_os = "macos") && !portable_column(key) {
                return None;
            }
            let category = if cfg!(target_os = "macos") && key == Company {
                "文档"
            } else {
                category
            };
            let matches = if query.is_empty() {
                category == group
            } else {
                column_label(key).to_lowercase().contains(query)
                    || prop.to_lowercase().contains(query)
            };
            (matches && (tags || key != Tags)).then_some(key)
        })
}

pub(crate) fn column_schemes(
    mut menu: PopupMenu,
    view: WeakEntity<Workspace>,
    id: PaneId,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(owner) = view.upgrade() else {
        return menu;
    };
    let ws = owner.read(cx);
    if !ws.folder_eligible(id) {
        return menu;
    }
    let t = ws.pane(id).tab();
    let path = t.path().to_owned();
    let recommendation = ws
        .desktop
        .view
        .folders
        .detected
        .get(&path)
        .copied()
        .filter(|_| ws.desktop.view.folders.recommend);
    for (label, full) in [("仅套用列", false), ("套用整套视图", true)] {
        let view = view.clone();
        let path = path.clone();
        menu = menu.submenu(tr(label), w, cx, move |mut m, _, _| {
            if full {
                m = m.label(tr("同时替换列, 排序, 分组, 视图和筛选"));
            }
            for (i, &(title, _)) in PRESETS.iter().enumerate() {
                let view = view.clone();
                let path = path.clone();
                let title = if recommendation == Some(i) {
                    format!("{} ({})", tr(title), tr("推荐"))
                } else {
                    tr(title).into()
                };
                m = m.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = view.update(cx, |ws, cx| {
                        if ws.pane(id).tab().path() == path {
                            ws.apply_preset(id, i, full, w, cx)
                        }
                    });
                }));
            }
            m
        });
    }
    menu
}

pub(crate) fn header(
    mut menu: PopupMenu,
    view: WeakEntity<Workspace>,
    id: PaneId,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(owner) = view.upgrade() else {
        return menu;
    };
    let ws = owner.read(cx);
    if !ws.folder_eligible(id) {
        return menu
            .item(
                PopupMenuItem::new(tr("列头设置...")).on_click(move |_, w, cx| {
                    let _ = view.update(cx, |ws, cx| ws.folder_editor(id, 0, w, cx));
                }),
            )
            .separator();
    }
    let t = ws.pane(id).tab();
    let folders = t.sort.extra.folders;
    let tags = !ws.desktop.quick_tools.disable_tags;
    let columns = ws.columns(id);
    let can_compute = columns.iter().any(|c| c.key.digest() || c.key.count());
    let selected = t.visible_selection().len();
    let busy = ws.metadata.working(id);
    let manual = t.sort.extra.manual;
    let order = view.clone();
    menu =
        menu.submenu(tr("排序方式"), w, cx, move |mut m, _, _| {
            for (title, mode) in FOLDERS {
                let owner = order.clone();
                m = m.item(
                    PopupMenuItem::new(tr(title))
                        .checked(mode == folders)
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |ws, cx| {
                                if !ws.folder_eligible(id) {
                                    return;
                                }
                                let mut r = ws.capture_folder(id);
                                r.view.extra.folders = mode;
                                r.view.extra.manual = false;
                                ws.install_folder(id, r, w, cx);
                            });
                        }),
                );
            }
            for (label, checked) in [("多列排序", false), ("手动排序", manual)] {
                let owner = order.clone();
                m = m.item(PopupMenuItem::new(tr(label)).checked(checked).on_click(
                    move |_, w, cx| {
                        let _ = owner.update(cx, |ws, cx| ws.folder_editor(id, 1, w, cx));
                    },
                ));
            }
            m
        });
    let v = view.clone();
    menu = menu.submenu(tr("分类列"), w, cx, move |mut m, w, cx| {
        for &group in column_groups() {
            let v = v.clone();
            let cols = columns.clone();
            m = m.submenu(tr(group), w, cx, move |mut sub, _, _| {
                for k in column_choices(group, "", tags) {
                    let v = v.clone();
                    sub = sub.item(
                        PopupMenuItem::new(column_label(k))
                            .disabled(k == Name)
                            .checked(cols.iter().any(|c| c.key == k))
                            .on_click(move |_, w, cx| {
                                let _ = v.update(cx, |ws, cx| ws.toggle_column(id, k, w, cx));
                            }),
                    );
                }
                sub
            });
        }
        m
    });
    let v = view.clone();
    menu = menu.item(
        PopupMenuItem::new(tr("列头设置...")).on_click(move |_, w, cx| {
            let _ = v.update(cx, |ws, cx| ws.folder_editor(id, 0, w, cx));
        }),
    );
    let v = view.clone();
    if busy {
        menu = menu.item(
            PopupMenuItem::new(tr("取消列计算")).on_click(move |_, _, cx| {
                let _ = v.update(cx, |ws, cx| {
                    ws.metadata.cancel(id);
                    cx.notify()
                });
            }),
        );
    } else if can_compute {
        menu = menu.submenu(tr("计算校验值和数量"), w, cx, move |mut m, _, _| {
            for (title, all) in [("选中文件", false), ("当前列表", true)] {
                let v = v.clone();
                m = m.item(
                    PopupMenuItem::new(tr(title))
                        .disabled(!all && selected == 0)
                        .on_click(move |_, _, cx| {
                            let _ = v.update(cx, |ws, cx| ws.compute_columns(id, all, None, cx));
                        }),
                );
            }
            m
        });
    }
    menu.separator()
}
const FOLDERS: [(&str, FolderOrder); 3] = [
    ("文件夹在前", FolderOrder::First),
    ("文件夹在后", FolderOrder::Last),
    ("文件和文件夹混合", FolderOrder::Mixed),
];
