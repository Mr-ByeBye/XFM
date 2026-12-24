//! 独立的网络位置页. 缓存行不能成为文件命令或拖放的数据源
use super::*;

use crate::display::Display;
use gpui::uniform_list;
use std::{collections::VecDeque, io, time::Duration};
use xfm_core::tr;
use xfm_filesystem::network::{self, Snapshot};

mod bucket;
pub(crate) use bucket::ObjectDrag;
mod entries;

mod path_bar;
mod remote;
mod sftp;
use entries::DirectoryGrid;

pub(super) fn server(text: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Some(host) = text.trim().strip_prefix("smb://") {
        let host = host.trim_end_matches('/');
        return (!host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)))
        .then(|| host.to_owned());
    }
    let host = text
        .trim()
        .trim_matches('"')
        .strip_prefix(r"\\")?
        .trim_end_matches('\\');
    (!host.is_empty() && !host.contains(['\\', '/']) && !matches!(host, "?" | "."))
        .then(|| host.to_owned())
}

#[derive(Clone, Default)]
enum Source {
    #[default]
    Home,
    Server(String),
    Cache(PathBuf),
}
#[derive(Default)]
pub(crate) struct Page {
    restore: Option<Arc<()>>,
    trail: path_bar::Trail,

    bucket: Option<bucket::Panel>,

    source: Source,
    loading: Option<Arc<()>>,
    error: Option<String>,
    rows: Vec<PathBuf>,
    snapshot: Option<Arc<Snapshot>>,
}

impl Page {
    fn begin_restore(&mut self) -> Arc<()> {
        let request = Arc::new(());
        self.restore = Some(request.clone());
        request
    }

    fn finish_restore(&mut self, request: &Arc<()>) -> bool {
        self.restore
            .take_if(|pending| Arc::ptr_eq(pending, request))
            .is_some()
    }
}

struct Write {
    path: PathBuf,
    directory: Option<xfm_core::Directory>,
}

#[derive(Default)]
pub(crate) struct Storage {
    #[cfg(windows)]
    mapping: bool,
    downloads: bucket::Downloads,
    root: Option<PathBuf>,
    pending: VecDeque<Write>,
    writing: Option<PathBuf>,
    failures: std::collections::HashSet<PathBuf>,
    share_readers: usize,
    cache_readers: usize,
}

impl Storage {
    // 共享枚举可能在系统中阻塞, 离线清单保留独立的读取名额
    fn readers(&mut self, local: bool) -> &mut usize {
        if local {
            &mut self.cache_readers
        } else {
            &mut self.share_readers
        }
    }
    fn start_read(&mut self, local: bool) -> bool {
        let active = self.readers(local);
        if *active >= 2 {
            return false;
        }
        *active += 1;
        true
    }

    pub(crate) fn new(index: Option<&Path>) -> Self {
        Self {
            root: index
                .and_then(Path::parent)
                .and_then(Path::parent)
                .map(Path::to_owned),
            ..Default::default()
        }
    }
    fn busy(&self, path: &Path) -> bool {
        self.writing.as_deref() == Some(path) || self.pending.iter().any(|w| w.path == path)
    }
    pub(crate) fn update(
        &mut self,
        path: PathBuf,
        directory: Option<xfm_core::Directory>,
        cx: &mut Context<Workspace>,
    ) {
        if self.root.is_none() {
            return;
        }
        self.pending.retain(|w| w.path != path);
        // 等待写回的清单只借用原始目录快照, 新刷新合并到同一位置
        if directory.is_some()
            && self
                .pending
                .iter()
                .filter(|x| x.directory.is_some())
                .count()
                >= 4
        {
            self.failures.insert(path);
            return;
        }
        self.pending.push_back(Write { path, directory });
        self.pump(cx)
    }
    fn pump(&mut self, cx: &mut Context<Workspace>) {
        if self.writing.is_some() {
            return;
        }
        let (Some(root), Some(job)) = (self.root.clone(), self.pending.pop_front()) else {
            return;
        };
        self.writing = Some(job.path.clone());
        let task = cx.background_spawn(async move {
            let result = match job.directory {
                Some(dir) => network::save(&root, &job.path, &dir),
                None => network::forget(&root, &job.path),
            };
            (job.path, result)
        });
        cx.spawn(async move |weak, cx| {
            let (path, result) = task.await;
            let _ = weak.update(cx, |ws, cx| {
                let s = &mut ws.browser.network;
                if result.is_err() {
                    s.failures.insert(path);
                } else {
                    s.failures.remove(&path);
                }
                s.writing = None;
                s.pump(cx);
                cx.notify();
            });
        })
        .detach()
    }
}

enum Reply {
    Shares(Vec<PathBuf>),
    Cached(Snapshot),
}

impl Workspace {
    pub(crate) fn network_address(
        &self,
        id: PaneId,
        bar: Div,
        width: f32,
        cx: &Context<Self>,
    ) -> (Div, f32) {
        let tab = self.pane(id).tab();
        if tab.virtual_location()
            || tab.search.active()
            || tab.listing.is_none()
            || crate::browser::drive_for(&self.browser.places, tab.path())
                != Some(xfm_platform::DriveKind::Network)
        {
            return (bar, width);
        }
        let path = tab.path().to_owned();
        let saved = self.desktop.network_locations.contains(&path);
        let writable = self.browser.network.root.is_some();
        let label = if !writable {
            tr("当前配置不可写, 离线清单不可用")
        } else if saved {
            tr("查看网络位置和离线清单")
        } else {
            tr("保存网络位置并缓存此目录清单")
        };
        let button = tool(("save-network", id.index()), "database", Some(label))
            .selected(saved)
            .disabled(!writable && !saved)
            .on_click(cx.listener(move |ws, _, w, cx| {
                let t = ws.pane(id).tab();
                if t.path() != path || t.search.active() || ws.privacy.active() {
                    return;
                }
                if !ws.desktop.network_locations.contains(&path) {
                    if ws.browser.network.root.is_none() {
                        return;
                    }
                    let Some(list) = &t.listing else { return };
                    let dir = list.directory.clone();
                    if ws.desktop.network_locations.len() >= 32 {
                        ws.panes[id.index()].tab_mut().show_error(
                            id,
                            tr("最多保存 32 个网络位置").into(),
                            cx,
                        );
                        return;
                    }
                    ws.desktop.network_locations.push(path.clone());
                    ws.browser.network.update(path.clone(), Some(dir), cx);
                    ws.remember(w);
                    cx.notify();
                } else {
                    ws.network_home(id, w, cx)
                }
            }));
        (bar.child(button), width - 30.)
    }

    pub(crate) fn network_home(&mut self, id: PaneId, w: &mut Window, cx: &mut Context<Self>) {
        if self.privacy.active() {
            return;
        }
        if let Some(i) = self
            .pane(id)
            .tabs
            .iter()
            .position(|t| xfm_core::is_network(t.path()) && t.navigation.pending().is_none())
        {
            let group = self.pane(id).tabs[i].group.clone();
            self.panes[id.index()].collapsed_groups.remove(&group);
            self.switch_tab(id, i, w, cx);
            if self.pane(id).current != i {
                return;
            }
            self.panes[id.index()].tab_mut().network = Page::default();
            cx.notify();
        } else {
            self.new_tab_at(id, xfm_core::NETWORK.into(), w, cx);
        }
    }
    pub(super) fn browse_shares(
        &mut self,
        id: PaneId,
        host: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.privacy.active() {
            return;
        }
        let id = if id == PaneId::Results {
            self.active
        } else {
            id
        };
        if !xfm_core::is_network(self.pane(id).tab().path()) {
            self.open_address(id, xfm_core::NETWORK.into(), w, cx);
        }
        if xfm_core::is_network(self.pane(id).tab().path()) {
            self.panes[id.index()].tab_mut().network = Page {
                source: Source::Server(host),
                ..Default::default()
            };
            self.refresh_network(id, cx);
        }
    }
    pub(crate) fn refresh_network(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.reload_network_child(id, cx) {
            return;
        }

        let page = &mut self.panes[id.index()].tab_mut().network;
        let source = page.source.clone();
        *page = Page {
            source: source.clone(),
            ..Default::default()
        };
        cx.notify();
        if matches!(source, Source::Home) {
            self.refresh_clouds(false, cx);
            return;
        }
        let storage = &mut self.browser.network;
        let local = matches!(source, Source::Cache(_));
        if !storage.start_read(local) {
            page.error = Some(tr("已有网络请求等待系统响应, 请稍后重试").into());
            return;
        }
        let root = storage.root.clone();
        let api = self.browser.platform.clone();
        let ticket = Arc::new(());
        page.loading = Some(ticket.clone());
        let wait = ticket.clone();
        cx.spawn(async move |weak, cx| {
            gpui::Timer::after(Duration::from_secs(10)).await;
            let _ = weak.update(cx, |ws, cx| {
                if let Some(page) = ws.pending_network(&wait) {
                    page.loading = None;
                    page.error = Some(tr("读取超时, 可重试或返回网络位置").into());
                    cx.notify()
                }
            });
        })
        .detach();
        let task = cx.background_spawn(async move {
            match source {
                Source::Server(host) => api.server_shares(&host).map(Reply::Shares),
                Source::Cache(path) => {
                    network::load(&root.ok_or(io::ErrorKind::PermissionDenied)?, &path)
                        .map(Reply::Cached)
                }
                _ => Err(io::ErrorKind::InvalidInput.into()),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |ws, cx| {
                *ws.browser.network.readers(local) -= 1;
                let Some(page) = ws.pending_network(&ticket) else {
                    return;
                };
                page.loading = None;
                match result {
                    Ok(Reply::Shares(rows)) => page.rows = rows,
                    Ok(Reply::Cached(snapshot)) => page.snapshot = Some(Arc::new(snapshot)),
                    Err(e)
                        if matches!(page.source, Source::Cache(_))
                            && e.kind() == io::ErrorKind::NotFound =>
                    {
                        page.error = Some(tr("请先打开一次该目录以生成清单").into())
                    }
                    Err(e)
                        if e.kind() == io::ErrorKind::InvalidInput
                            && matches!(page.source, Source::Server(_)) =>
                    {
                        page.error = Some(tr("请输入有效的服务器名或 IP 地址").into())
                    }
                    Err(e) => page.error = Some(format!("{} - {e}", tr("读取失败"))),
                }
                cx.notify();
            });
        })
        .detach()
    }

    fn pending_network(&mut self, ticket: &Arc<()>) -> Option<&mut Page> {
        self.panes
            .iter_mut()
            .flat_map(|p| p.tabs.iter_mut())
            .find(|t| {
                xfm_core::is_network(t.path())
                    && t.network
                        .loading
                        .as_ref()
                        .is_some_and(|x| Arc::ptr_eq(x, ticket))
            })
            .map(|t| &mut t.network)
    }

    pub(super) fn network_view(&self, id: PaneId, width: f32, cx: &Context<Self>) -> Div {
        let tab = self.pane(id).tab();
        let page = &tab.network;

        if let Some(panel) = &page.bucket {
            return self.bucket_view(id, panel, width, cx);
        }

        if matches!(page.source, Source::Home) {
            return self.storage_home(id, width, cx);
        }

        let p = self.palette;
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden();

        let hint = |text: String| {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(p.muted)
                .px(theme::INSET)
                .py(theme::GAP)
                .whitespace_normal()
                .child(text)
        };
        if page.loading.is_some() {
            return body.child(hint(tr("正在读取").into()));
        }
        if let Some(error) = &page.error {
            return body.child(hint(error.clone()));
        }
        if let Some(snap) = page.snapshot.clone() {
            let count = snap.rows.len();
            let date = file_list::modified_text(snap.saved).unwrap_or_default();
            body = body.child(hint(format!(
                "{}  {}   {count}/{}",
                tr("缓存时间"),
                date,
                snap.total
            )));
            if count == 0 {
                return body.child(hint(tr("没有可显示的项目").into()));
            }
            let tiles = DirectoryGrid::new(self, id, width);
            return body.child(
                uniform_list(
                    ("cached-folders", id.index()),
                    count.div_ceil(tiles.grid.cols),
                    move |range, _, _| range.map(|line| tiles.snapshot(&snap.rows, line)).collect(),
                )
                .flex_1()
                .min_h_0(),
            );
        }
        let paths = &page.rows;
        let count = paths.len();
        if count == 0 {
            return body.child(hint(tr("未找到可见共享目录").into()));
        }
        let cols = self.pane(id).tab().display.grid(width).cols;

        let list = uniform_list(
            ("network-list", id.index()),
            count.div_ceil(cols),
            cx.processor(move |ws, range: std::ops::Range<usize>, _, cx| {
                let paths = &ws.pane(id).tab().network.rows;
                range
                    .map(|line| {
                        let mut row = div().flex().w(px(width));
                        let start = line * cols;
                        for (offset, path) in paths
                            .get(start..)
                            .unwrap_or_default()
                            .iter()
                            .take(cols)
                            .enumerate()
                        {
                            row = row.child(
                                ws.network_row(id, start + offset, path, false, width, cx)
                                    .w(px(width / cols as f32)),
                            );
                        }
                        row
                    })
                    .collect::<Vec<_>>()
            }),
        );
        body.child(list.flex_1().min_h_0())
    }

    fn network_row(
        &self,
        id: PaneId,
        i: usize,
        path: &Path,
        home: bool,
        width: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let target = path.to_owned();
        let cache_path = target.clone();
        let saved = self.desktop.network_locations.iter().any(|x| x == path);
        let busy = self.browser.network.busy(path);
        let allowed = self.browser.network.root.is_some();
        let name = path.display().to_string();
        let path = path.to_owned();

        let layout = bucket::home::Layout::new(self.pane(id).tab().display, width);

        // 只使用侧边栏已有的卷信息, 不探测 NAS 路径.
        let mounted = self.browser.places.iter().any(|place| {
            place.drive_kind == Some(xfm_platform::DriveKind::Network)
                && cloud::same(&place.path, &path)
        });
        let entry = layout.tile(
            ("open-share", i),
            p,
            if mounted {
                ("disk", p.muted)
            } else {
                ("folder-path", p.folder)
            },
            name.clone(),
            if saved {
                tr("已保存").into()
            } else {
                tr("网络位置").into()
            },
        );

        let entry = entry
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx))
            .on_click(cx.listener(move |ws, _, w, cx| ws.navigate(id, target.clone(), w, cx)));

        let text_cache = layout.detailed && width >= 540.;
        let cache = Button::new(("load-cache", i))
            .small()
            .ghost()
            .when(text_cache, |d| d.label(tr("查看缓存")))
            .when(!text_cache, |d| {
                d.child(icon("database")).tooltip(tr("查看缓存"))
            })
            .disabled(busy || !allowed)
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.panes[id.index()].tab_mut().network.source = Source::Cache(cache_path.clone());
                ws.refresh_network(id, cx)
            }));
        let (symbol, tip) = if saved {
            ("close", tr("移除位置和离线清单, 不删除原文件"))
        } else {
            ("plus", tr("保存网络位置"))
        };
        let change = tool(
            ("network-save", i),
            symbol,
            Some(if allowed {
                tip
            } else {
                tr("当前配置不可写, 离线清单不可用")
            }),
        )
        .disabled(!allowed)
        .on_click(cx.listener(move |ws, _, w, cx| {
            if !allowed || ws.privacy.active() {
                return;
            }
            if saved {
                ws.desktop.network_locations.retain(|p| p != &path);
                ws.browser.network.update(path.clone(), None, cx);
                for tab in ws.panes.iter_mut().flat_map(|p| p.tabs.iter_mut()) {
                    if matches!(&tab.network.source,Source::Cache(p) if p==&path) {
                        tab.network = Page::default()
                    }
                }
            } else if ws.desktop.network_locations.len() < 32
                && !ws.desktop.network_locations.contains(&path)
            {
                ws.desktop.network_locations.push(path.clone());
            } else {
                ws.panes[id.index()].tab_mut().show_error(
                    id,
                    tr("最多保存 32 个网络位置").into(),
                    cx,
                );
                return;
            }
            ws.remember(w);
            cx.notify()
        }));

        let (row, actions) = (layout.line(p), layout.controls());

        row.id(("share-row", i))
            .child(entry)
            .child(actions.when(home, |d| d.child(cache)).child(change))
    }
}

#[test]
fn offline_cache_remains_available_when_servers_are_stuck() {
    let mut storage = Storage::default();
    assert!(storage.start_read(false));
    assert!(storage.start_read(false));
    assert!(!storage.start_read(false));
    assert!(storage.start_read(true));
    assert!(storage.start_read(true));
    assert!(!storage.start_read(true));
}

#[test]
fn server_input_is_explicit_and_does_not_intercept_share_paths() {
    assert_eq!(server(r"\\files-1\"), Some("files-1".into()));
    assert_eq!(server(r"\\192.168.0.2"), Some("192.168.0.2".into()));
    for input in [
        r"C:\docs",
        r"\\files\share",
        r"\\?\D:\",
        r"\\.\",
        r"\relative",
        "",
    ] {
        assert_eq!(server(input), None)
    }
}

#[test]
fn latest_restore_wins_in_either_completion_order() {
    for older_first in [true, false] {
        let mut page = Page::default();
        let a = page.begin_restore();
        let b = page.begin_restore();
        if older_first {
            assert!(!page.finish_restore(&a));
        }
        assert!(page.finish_restore(&b));
        assert!(!page.finish_restore(&a));
        assert!(!page.finish_restore(&b));
        let c = page.begin_restore();
        page = Page::default();
        assert!(!page.finish_restore(&c));
    }
}
