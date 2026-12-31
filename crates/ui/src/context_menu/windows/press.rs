//! 右键按下只查询, 松开并核对本次目标后才把选择通道交给弹窗.
use super::*;
use std::time::{Duration, Instant};
use xfm_platform::{DriveKind, ShellRow};

pub(super) struct Reply {
    pub parent: u32,
    pub items: Vec<ShellRow>,
    pub in_flight: Vec<u32>,
}

pub(super) struct Query {
    pub route: u32,
    pub send: mpsc::SyncSender<u32>,
    pub cancel: Arc<AtomicBool>,
    pub rx: async_channel::Receiver<Reply>,
    pub error: Option<std::io::ErrorKind>,
}

// 关闭弹窗时取消未完成的查询. 已就绪的查询只断开选择通道,
// 由宿主释放菜单和目标后短时复用进程, 不复用菜单或命令
#[derive(Default)]
pub(super) struct Pending(pub Option<Query>);

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(query) = &self.0
            && !matches!(query.rx.try_recv(), Ok(Reply { parent: 0, .. }))
        {
            query.cancel.store(true, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Plan {
    pub root: Option<u32>,
    pub origins: [u64; priority::SOURCES],
    learn: bool,
}
impl Plan {
    pub fn routes(self) -> impl Iterator<Item = (u32, Option<u64>)> {
        let single = self
            .root
            .filter(|&r| r != priority::LEAF)
            .map(|r| (r, self.learn.then_some(0)));
        single.into_iter().chain(
            self.origins
                .into_iter()
                .enumerate()
                .filter(|(_, v)| *v != 0)
                .map(|(i, v)| (priority::LEAF + i as u32 * QUICK, Some(v))),
        )
    }
    fn pin(&mut self, source: Option<u64>) {
        let Some(id) = source.map(|v| v & !layout::FLAT).filter(|id| *id != 0) else {
            self.learn = true;
            self.full();
            return;
        };
        if self.root.is_some_and(|id| !priority::leaf(id)) {
            self.full();
            return;
        }
        if self.origins.contains(&id) {
            return;
        }
        if let Some(v) = self.origins.iter_mut().find(|k| **k == 0) {
            *v = id;
            self.root = Some(priority::LEAF);
        } else {
            self.full()
        }
    }
    fn full(&mut self) {
        self.root = Some(0);
        self.origins.fill(0);
    }
}

pub(super) struct Press {
    pane: PaneId,
    tab: usize,
    dir: PathBuf,
    at: Point<Pixels>,
    paths: Vec<PathBuf>,
    hidden: Vec<String>,
    extended: bool,
    started: Instant,
    snapshot: Arc<()>,
    clipboard: Option<u32>,
    pub queries: Vec<Query>,
    plan: Plan,
}

impl WindowsMenus {
    pub(crate) fn cancel_press(&mut self) {
        self.dwell = self.dwell.wrapping_add(1);
        if let Some(press) = self.press.take() {
            // 已完成查询的宿主可以继续服务下一次右键, 菜单和命令通道必须释放
            for q in press.queries {
                drop(Pending(Some(q)));
            }
        }
    }
}

impl Workspace {
    // 仅用户主动选中一个本地文件并停留时提前查询. 经过列表, 切换目录或启动时不遍历扩展
    pub(crate) fn plan_selected_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        entry: &Entry,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.windows_native_menu
            || self.privacy.active()
            || entry.symlink
            || entry.kind != Kind::File
            || entry.details.attributes().is_some_and(|a| a.offline)
            || !self.menu_order.iter().any(|id| id.starts_with("leaf:*|"))
            || !self.local_menu_list(pane)
        {
            return;
        }
        let entry = entry.clone();
        let tick = self.menus.dwell;
        cx.spawn_in(w, async move |weak, cx| {
            gpui::Timer::after(Duration::from_millis(240)).await;
            let Ok(Some(start)) = weak.update_in(cx, |ws, w, cx| {
                let tab = ws.pane(pane).tab();
                if ws.menus.dwell != tick
                    || ws.menus.press.is_some()
                    || w.mouse_position() != at
                    || ws.active != pane
                    || tab.selection.len() != 1
                    || !tab.selection.contains(&entry.path)
                    || tab.visible()?.row_for(&entry.path).is_none()
                {
                    return None;
                }
                ws.press_menu(pane, at, &entry, false, w, cx);
                ws.menus.press.as_ref().map(|p| p.started)
            }) else {
                return;
            };
            gpui::Timer::after(Duration::from_secs(2)).await;
            let _ = weak.update(cx, |ws, _| {
                if ws.menus.press.as_ref().is_some_and(|p| p.started == start) {
                    ws.menus.cancel_press();
                }
            });
        })
        .detach();
    }

    pub(super) fn local_menu_list(&self, pane: PaneId) -> bool {
        let tab = self.pane(pane).tab();
        pane != PaneId::Results
            && tab.normal_listing().is_some()
            && tab.preview.is_none()
            && !tab.virtual_location()
            && tab.navigation.pending().is_none()
            && tab.error.is_none()
            && !tab.search.recursive()
            && !tab.tree_active()
            && crate::browser::drive_for(&self.browser.places, tab.path()) == Some(DriveKind::Fixed)
    }

    pub(crate) fn press_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        entry: &Entry,
        extended: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.windows_native_menu
            || self.privacy.active()
            || self.menus.showing()
            || !w.is_window_active()
            || !self.local_menu_list(pane)
        {
            return;
        }
        let tab = self.pane(pane).tab();
        if tab.selection.len() > 64 || entry.symlink || entry.path.parent() != Some(tab.path()) {
            return;
        }
        if !self
            .menu_order
            .iter()
            .any(|k| k.starts_with("leaf:") || k.starts_with("ext:") || k == "win:inline")
        {
            return;
        }
        let Some(list) = tab.visible() else {
            return;
        };
        let snapshot = list.snapshot.clone();
        let clipboard = self.browser.platform.clipboard_sequence();
        let tab_id = tab.id;
        let dir = tab.path().to_owned();
        let paths = self.menu_paths(pane, Some(entry));
        let plan = self.menu_plan(
            extended,
            true,
            layout::PinScope::Selection,
            &paths,
            Some(entry),
        );
        if plan.root.is_none() || paths.iter().any(|p| p.parent() != Some(&dir)) {
            return;
        }
        if self.matching_press(pane, at, &paths, extended)
            && self.menus.press.as_ref().is_some_and(|p| p.plan == plan)
        {
            return;
        }
        self.menus.cancel_press();
        self.menus.generation = self.menus.generation.wrapping_add(1);
        let started = Instant::now();
        let queries = plan
            .routes()
            .map(|(id, origin)| {
                self.query_menu(
                    pane,
                    at,
                    MenuTarget::Listing(Some(entry)),
                    (extended, id, origin),
                    w,
                    cx,
                )
            })
            .collect();
        self.menus.press = Some(Press {
            pane,
            tab: tab_id,
            dir,
            at,
            paths,
            hidden: self.hidden_native_menu_items.clone(),
            extended,
            started,
            snapshot,
            clipboard,
            queries,
            plan,
        });
    }

    fn matching_press(
        &self,
        pane: PaneId,
        at: Point<Pixels>,
        paths: &[PathBuf],
        extended: bool,
    ) -> bool {
        let Some(press) = &self.menus.press else {
            return false;
        };
        let tab = self.pane(pane).tab();
        !self.windows_native_menu
            && self.local_menu_list(pane)
            && press.pane == pane
            && press.tab == tab.id
            && press.dir == tab.path()
            && press.at == at
            && press.extended == extended
            && press.paths == paths
            && press.hidden == self.hidden_native_menu_items
            && tab
                .visible()
                .is_some_and(|list| Arc::ptr_eq(&press.snapshot, &list.snapshot))
            && press.clipboard == self.browser.platform.clipboard_sequence()
            && press.started.elapsed() < Duration::from_secs(2)
            && press
                .queries
                .iter()
                .all(|q| !q.cancel.load(Ordering::Acquire))
    }

    pub(super) fn take_press(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        paths: &[PathBuf],
        extended: bool,
        plan: Plan,
    ) -> Option<Vec<Query>> {
        let matches = self.matching_press(pane, at, paths, extended);
        let press = self.menus.press.take()?;
        if matches && plan == press.plan {
            Some(press.queries)
        } else {
            for q in press.queries {
                drop(Pending(Some(q)));
            }
            None
        }
    }

    pub(super) fn query_menu(
        &mut self,
        pane: PaneId,
        at: Point<Pixels>,
        target: MenuTarget<'_>,
        (extended, route, origin): (bool, u32, Option<u64>),
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Query {
        let (send, choice) = mpsc::sync_channel(12);
        let (tx, rx) = async_channel::bounded(16);
        let cancel = Arc::new(AtomicBool::new(false));
        // 完整查询在监督线程取得首层时就排好去重所需的子菜单, 不等 UI 逐层回传
        // 只取走一次发送端, 关闭弹窗后宿主不会等自己断开
        let early = std::cell::Cell::new((route == 0).then(|| send.clone()));
        let bridge = ShellBridge {
            origin,
            cascade: self
                .menus
                .open
                .as_ref()
                .filter(|p| is_quick(route) && p.routes.get(&route) == Some(&route))
                .and_then(|p| p.cascade_name(route)),
            priority: priority::source(route),
            choice,
            rows: Box::new(move |parent, items| {
                if tx.is_closed() {
                    return false;
                }
                let in_flight = if parent == 0 {
                    early
                        .take()
                        .map(|send| native::begin_batch(&items, &send))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                tx.try_send(Reply {
                    parent,
                    items,
                    in_flight,
                })
                .is_ok()
            }),
        };
        let ok = self.open_shell_menu(
            pane,
            at,
            target,
            (
                Some(route),
                ShellInteraction {
                    bridge: Some(bridge),
                    cancel: cancel.clone(),
                    extended,
                },
            ),
            w,
            cx,
        );
        Query {
            route,
            send,
            rx,
            cancel,
            error: (!ok).then_some(std::io::ErrorKind::Other),
        }
    }

    // 默认布局无需克隆选区或启动查询. 过滤隐藏和已分组的命令后再决定查询范围
    pub(super) fn menu_plan(
        &self,
        extended: bool,
        direct: bool,
        scope: layout::PinScope,
        paths: &[PathBuf],
        hit: Option<&Entry>,
    ) -> Plan {
        let mut hidden: Option<HashSet<String>> = None;
        let old = priority::plan(
            self.menu_order
                .iter()
                .take(layout::LIMIT)
                .map(String::as_str)
                .filter(|id| {
                    if *id != "win:inline" && !id.starts_with("ext:") {
                        return false;
                    }
                    if self
                        .menu_groups
                        .get(*id)
                        .and_then(|s| layout::group_name(s))
                        .is_some()
                        && *id != "win:inline"
                    {
                        return false;
                    }
                    if extended || self.hidden_native_menu_items.is_empty() {
                        return true;
                    }
                    let label = layout::title(id);
                    let raw = id.strip_prefix("ext:").unwrap_or(&label);
                    let key = xfm_platform::menu_label_key;
                    let hidden = hidden.get_or_insert_with(|| {
                        self.hidden_native_menu_items
                            .iter()
                            .map(|name| key(name))
                            .collect()
                    });
                    !hidden.contains(&key(raw))
                        && !hidden.contains(&key(&label))
                        && !hidden.contains(&key(&format!("XFM - {label}")))
                }),
            direct,
            scope,
        )
        .filter(|&id| id == 0 || !paths.is_empty());
        let mut plan = Plan {
            root: old,
            ..Plan::default()
        };
        if !self.menu_order.iter().any(|k| k.starts_with("leaf:")) {
            return plan;
        }
        let regular = hit.is_some_and(|e| e.kind == Kind::File && !e.symlink);
        let dir = hit.is_some_and(|e| e.kind == Kind::Directory);
        let masks = if !extended && regular {
            visibility::selection(&self.menu_hides, paths)
        } else {
            Default::default()
        };
        for id in self.menu_order.iter().take(layout::LIMIT) {
            let Some((_, title, _, target)) = layout::leaf_parts(id) else {
                continue;
            };
            let source = self.menu_origins.get(id).copied();
            let visible = match scope {
                layout::PinScope::Selection => {
                    shortcuts::applies(paths, dir, title, target, source.is_some())
                }
                layout::PinScope::Background => target == "@",
                layout::PinScope::Drive => false,
            };
            if !visible || masks.has(id) {
                continue;
            }
            if !direct
                || extended
                || paths.is_empty()
                || hit
                    .is_none_or(|e| e.symlink || e.details.attributes().is_some_and(|a| a.offline))
            {
                plan.full();
                break;
            }
            plan.pin(source);
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_queries_are_deduplicated_and_bounded() {
        let mut plan = Plan::default();
        assert!(plan.routes().next().is_none());
        for origin in [9, 9 | layout::FLAT, 4, 9, 8] {
            plan.pin(Some(origin));
        }
        assert_eq!(
            plan.routes().collect::<Vec<_>>(),
            [
                (priority::LEAF, Some(9)),
                (priority::LEAF + QUICK, Some(4)),
                (priority::LEAF + 2 * QUICK, Some(8))
            ]
        );
        plan.pin(Some(7));
        assert_eq!(plan.routes().collect::<Vec<_>>(), [(0, None)]);
        plan.pin(None);
        assert_eq!(plan.routes().collect::<Vec<_>>(), [(0, Some(0))]);
        let mut mixed = Plan {
            root: Some(0),
            ..Plan::default()
        };
        mixed.pin(Some(12));
        assert_eq!(mixed.routes().collect::<Vec<_>>(), [(0, None)]);
    }

    #[test]
    fn closing_popup_cancels_only_unfinished_unclaimed_queries() {
        for (claimed, reply) in [
            (false, None),
            (false, Some(xfm_platform::SHELL_READING)),
            (false, Some(0)),
            (true, Some(0)),
        ] {
            let cancel = Arc::new(AtomicBool::new(false));
            let (send, commands) = mpsc::sync_channel(1);
            let (rows, rx) = async_channel::bounded(1);
            let mut pending = Pending(Some(Query {
                route: 0,
                send,
                cancel: cancel.clone(),
                rx,
                error: None,
            }));
            if let Some(route) = reply {
                rows.try_send(Reply {
                    parent: route,
                    items: Vec::new(),
                    in_flight: Vec::new(),
                })
                .unwrap();
            }
            let query = if claimed { pending.0.take() } else { None };
            drop(pending);
            assert_eq!(cancel.load(Ordering::Acquire), !claimed && reply != Some(0));
            assert!(commands.try_recv().is_err());
            if let Some(query) = query {
                assert_eq!(query.rx.try_recv().unwrap().parent, 0);
            }
        }
    }
}
