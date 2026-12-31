use super::*;
use std::{
    cmp::Ordering,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
use xfm_core::SortKey::*;
pub(super) struct Job {
    pub(super) manual: bool,
    pub(super) uses_git: bool,
    pub(super) resort: bool,
    stop: Arc<AtomicBool>,
    done: usize,
    total: usize,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed)
    }
}
impl Cache {
    pub(crate) fn progress(&self, id: PaneId) -> Option<String> {
        let j = self.jobs[id.index()].as_ref()?;
        Some(format!("{} / {}  x", j.done, j.total))
    }
    pub(crate) fn working(&self, id: PaneId) -> bool {
        self.jobs[id.index()].is_some()
    }
    pub(crate) fn cancel(&mut self, id: PaneId) {
        self.jobs[id.index()] = None;
    }
    pub(in crate::file_list) fn current(
        &self,
        k: SortKey,
        e: &Entry,
        list: &crate::tab::Listing,
    ) -> Option<String> {
        if k.count()
            && !self
                .get(e)?
                .counts
                .as_ref()?
                .ptr_eq(&Arc::downgrade(&list.directory.entries))
        {
            return None;
        }
        self.text(k, e)
    }
}
fn cmp(a: &str, b: &str, extra: xfm_core::SortOptions, descending: bool) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, false) | (false, true) => {
            let order = a.is_empty().cmp(&b.is_empty());
            if extra.empty_first ^ descending {
                order.reverse()
            } else {
                order
            }
        }
        _ => match (
            a.trim_end_matches('%').parse::<f64>(),
            b.trim_end_matches('%').parse::<f64>(),
        ) {
            (Ok(x), Ok(y)) => x.total_cmp(&y),
            _ => extra.names(a.as_ref(), b.as_ref()),
        },
    }
}
enum Update {
    Progress(usize, Vec<(PathBuf, Value)>),
    Done(Option<crate::tab::Listing>),
}
impl Workspace {
    pub(crate) fn sort_metadata(&mut self, id: PaneId, cx: &mut Context<Self>) {
        self.metadata.cancel(id);
        self.columns_task(id, None, cx);
    }
    pub(crate) fn compute_columns(
        &mut self,
        id: PaneId,
        all: bool,
        one: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.columns_task(id, Some((all, one)), cx)
    }
    fn columns_task(
        &mut self,
        id: PaneId,
        explicit: Option<(bool, Option<PathBuf>)>,
        cx: &mut Context<Self>,
    ) {
        if !self.folder_eligible(id) || self.metadata.working(id) {
            return;
        }
        let tab = self.pane(id).tab();
        let Some(mut list) = tab.listing.clone().filter(|l| l.branches.is_none()) else {
            return;
        };
        let sort = tab.sort;
        let mut keys = vec![];
        if !sort.extra.manual {
            for k in
                std::iter::once(sort.key).chain(sort.extra.then.into_iter().flatten().map(|c| c.0))
            {
                if k.derived()
                    && (k != GitStatus || self.desktop.git_enabled())
                    && !keys.contains(&k)
                {
                    keys.push(k)
                }
            }
        }
        let reorder = !keys.is_empty();
        if !reorder && explicit.is_none() {
            return;
        }
        let manual: Vec<_> = self
            .columns(id)
            .iter()
            .map(|c| c.key)
            .filter(|k| k.digest() || k.count())
            .collect();
        if !reorder && manual.is_empty() {
            return;
        }
        // 首次查询完成后由同一个状态任务触发排序, 避免排序再启动一次 Git
        let uses_git = keys.contains(&GitStatus);
        let report = uses_git
            .then(|| self.metadata.git_report(id, tab.path()))
            .flatten();
        let selected = tab.selection.snapshot();
        let total = list.order.len();
        let snapshot = list.snapshot.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let job = Job {
            manual: explicit.is_some(),
            uses_git,
            resort: false,
            stop: stop.clone(),
            done: 0,
            total,
        };
        let api = self.browser.platform.clone();
        let pins = self.marks.pins.clone();
        let cached: HashMap<_, _> = if keys.iter().any(|k| k.digest() || k.count()) {
            self.metadata
                .values
                .iter()
                .filter_map(|(path, value)| {
                    let fields: HashMap<_, _> = keys
                        .iter()
                        .filter(|k| {
                            !k.count()
                                || value.counts.as_ref().is_some_and(|w| {
                                    w.ptr_eq(&Arc::downgrade(&list.directory.entries))
                                })
                        })
                        .filter_map(|k| value.fields.get(k).map(|s| (*k, s.clone())))
                        .collect();
                    (!fields.is_empty()).then(|| (path.clone(), (value.stamp, fields)))
                })
                .collect()
        } else {
            HashMap::new()
        };
        self.metadata.jobs[id.index()] = Some(job);
        let (send, recv) = async_channel::bounded(2);
        let worker = stop.clone();
        cx.background_spawn(async move {
            let stopped = || worker.load(Relaxed);
            let git = report.as_ref().and_then(|r| r.states.as_ref().ok());
            let snapshot_entries = list.directory.entries.clone();
            let entries = &snapshot_entries;
            let mut values = HashMap::new();
            let mut batch = Vec::new();
            let cols = keys.iter().map(|&k| (k, 0.)).collect::<Vec<_>>();
            let mut last = std::time::Instant::now();
            for (n, &i) in list.order.iter().enumerate() {
                if stopped() {
                    return;
                }
                let e = &entries[i];
                let do_manual = explicit.as_ref().is_some_and(|(all, one)| {
                    *all || one
                        .as_ref()
                        .map_or_else(|| selected.contains(&e.path), |p| p == &e.path)
                });
                let mut v = Value {
                    stamp: (e.modified, e.size),
                    ..Default::default()
                };
                if let Some(src) = source(e, &cols).filter(|s| !matches!(s, Source::Cloud)) {
                    v = read(e, src, api.as_ref(), &keys);
                }
                if let Some((stamp, prior)) = cached.get(&e.path)
                    && *stamp == v.stamp
                {
                    v.fields.extend(prior.clone())
                }
                if do_manual
                    && !e.symlink
                    && !e.details.attributes().is_some_and(|a| a.link || a.offline)
                {
                    let needed: Vec<_> = manual
                        .iter()
                        .copied()
                        .filter(|k| {
                            k.digest() && e.kind == xfm_core::Kind::File
                                || k.count() && e.kind == xfm_core::Kind::Directory
                        })
                        .collect();
                    if !needed.is_empty() {
                        if api.preview_summary_access(&e.path) == xfm_platform::PreviewAccess::Local
                            && let Ok(data) =
                                xfm_filesystem::columns::calculate(&e.path, &needed, &stopped)
                        {
                            v.fields.extend(data);
                        } else {
                            for k in needed {
                                v.fields.insert(k, String::new());
                            }
                        }
                        if e.kind == xfm_core::Kind::Directory {
                            v.counts = Some(Arc::downgrade(entries))
                        }
                    }
                }
                if reorder {
                    let fields = keys
                        .iter()
                        .map(|k| match k {
                            ModifiedDay | ModifiedClock | AccessDay | AccessClock | CreatedDay
                            | CreatedClock => columns::text(*k, e, String::new),
                            GitStatus => git
                                .and_then(|state| state.get(e.name()))
                                .map(|s| s.label().to_owned())
                                .unwrap_or_default(),
                            Allocated | AllocatedBar => {
                                v.fields.get(&AllocatedBytes).cloned().unwrap_or_default()
                            }
                            _ => v.fields.get(k).cloned().unwrap_or_default(),
                        })
                        .collect::<Vec<_>>();
                    values.insert(i, fields);
                }
                if !v.fields.is_empty() {
                    batch.push((e.path.clone(), v))
                }
                if n + 1 == total || batch.len() >= 256 || last.elapsed().as_millis() >= 120 {
                    if send
                        .send_blocking(Update::Progress(n + 1, std::mem::take(&mut batch)))
                        .is_err()
                    {
                        return;
                    }
                    last = std::time::Instant::now();
                }
            }
            if stopped() {
                return;
            }
            let result = reorder.then(|| {
                let mut order = list.normal_order.to_vec();
                order.sort_unstable_by(|&i, &j| {
                    xfm_core::compare_fields(
                        &entries[i],
                        &entries[j],
                        sort,
                        || (None, None),
                        |k| {
                            let Some(x) = keys.iter().position(|key| *key == k) else {
                                return Ordering::Equal;
                            };
                            cmp(
                                &values[&i][x],
                                &values[&j][x],
                                sort.extra,
                                sort.rank(k).is_some_and(|v| v.1),
                            )
                        },
                    )
                });
                if sort.extra.group.is_some() {
                    order.sort_by_cached_key(|&i| sort.extra.group_rank(&entries[i]))
                }
                list.normal_order = order.into();
                list.ranked(&pins)
            });
            send.send_blocking(Update::Done(result)).ok();
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            while let Ok(update) = recv.recv().await {
                if stop.load(Relaxed) {
                    return;
                }
                if weak
                    .update(cx, |ws, cx| {
                        let t = ws.pane(id).tab();
                        if t.sort != sort
                            || t.navigation.pending().is_some()
                            || !t
                                .visible()
                                .is_some_and(|l| Arc::ptr_eq(&snapshot, &l.snapshot))
                        {
                            ws.metadata.cancel(id);
                            cx.notify();
                            return;
                        }
                        match update {
                            Update::Progress(done, updates) => {
                                if let Some(j) = &mut ws.metadata.jobs[id.index()] {
                                    j.done = done
                                }
                                for (path, value) in updates {
                                    ws.metadata.merge(path, value)
                                }
                            }
                            Update::Done(list) => {
                                if let Some(list) = list
                                    && (!uses_git || ws.desktop.git_enabled())
                                {
                                    ws.panes[id.index()].tab_mut().install(list, true)
                                }
                                let resort = ws.metadata.jobs[id.index()]
                                    .as_ref()
                                    .is_some_and(|j| j.resort);
                                ws.metadata.cancel(id);
                                if resort {
                                    ws.sort_metadata(id, cx);
                                }
                            }
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        cx.notify()
    }
}
