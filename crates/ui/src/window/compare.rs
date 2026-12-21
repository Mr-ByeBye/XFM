use super::{PaneId, Workspace};
use gpui::prelude::*;
use gpui::{Context, Window};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfm_core::{Intent, tr};
use xfm_filesystem::compare::{Diff, Mode};
struct Link {
    ids: [usize; 2],
    roots: [PathBuf; 2],
    waiting: Option<(PaneId, PathBuf)>,
}
#[derive(Default)]
pub(super) struct State {
    link: Option<Link>,
    marks: HashMap<PathBuf, Diff>,
    snapshots: Option<[Arc<()>; 2]>,
    running: Option<Arc<AtomicBool>>,
}
impl State {
    pub(super) fn clear(&mut self) {
        if let Some(c) = self.running.take() {
            c.store(true, Ordering::Relaxed)
        }
        self.marks = HashMap::new();
        self.snapshots = None;
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.clear()
    }
}
impl Workspace {
    pub(super) fn linked_browsing(&self) -> bool {
        self.dual
            && self
                .comparison
                .link
                .as_ref()
                .is_some_and(|link| link.ids == self.pair_ids())
    }

    pub(super) fn comparing(&self) -> bool {
        self.comparison.running.is_some()
    }

    pub(crate) fn reset_dual_tools(&mut self) {
        self.comparison = State::default();
    }

    pub(super) fn pair_ready(&self) -> bool {
        self.dual
            && self.panes[..2].iter().all(|p| {
                let t = p.tab();
                #[cfg(windows)]
                if t.device().is_some() {
                    return false;
                }
                !t.virtual_location()
                    && !t.search.active()
                    && !t.tree_active()
                    && t.navigation.pending().is_none()
                    && t.error.is_none()
                    && t.listing.is_some()
            })
    }
    fn pair_ids(&self) -> [usize; 2] {
        [self.panes[0].tab().id, self.panes[1].tab().id]
    }
    pub(super) fn link_browse(&mut self, cx: &mut Context<Self>) {
        let label = if self.linked_browsing() {
            self.comparison.link = None;
            "同步浏览已关闭"
        } else if !self.pair_ready() {
            self.shell_menu_feedback(tr("请先在双栏打开普通目录"), cx);
            return;
        } else {
            self.comparison.link = Some(Link {
                ids: self.pair_ids(),
                roots: std::array::from_fn(|i| self.panes[i].tab().path().to_owned()),
                waiting: None,
            });
            "同步浏览已开启"
        };
        self.show_file_message(tr(label).into(), cx)
    }
    pub(crate) fn after_comparison_navigation(
        &mut self,
        id: PaneId,
        changed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if id == PaneId::Results {
            return;
        }
        if self.comparison.snapshots.is_some() && !self.current_compare() {
            self.comparison.clear()
        }
        let Some(link) = self.comparison.link.as_ref() else {
            return;
        };
        let here = self.pane(id).tab().path();
        if link.ids != self.pair_ids() || !self.dual || self.pane(id).tab().error.is_some() {
            self.comparison.link = None;
            self.show_file_message(tr("同步浏览已关闭").into(), cx);
            return;
        }
        if let Some((pane, path)) = &link.waiting
            && *pane == id
            && here == path
        {
            if let Some(link) = &mut self.comparison.link {
                link.waiting = None
            }
            return;
        }
        if !changed {
            return;
        }
        let Ok(rel) = here.strip_prefix(&link.roots[id.index()]) else {
            self.comparison.link = None;
            self.show_file_message(tr("同步浏览已关闭").into(), cx);
            return;
        };
        let other = id.other();
        let target = link.roots[other.index()].join(rel);
        if self.pane(other).tab().path() == target {
            return;
        }
        if !self.pair_ready() {
            self.comparison.link = None;
            self.show_file_message(tr("同步浏览已关闭").into(), cx);
            return;
        }
        if let Some(link) = &mut self.comparison.link {
            link.waiting = Some((other, target.clone()))
        }
        self.request_directory(other, Intent::Open(target), w, cx);
    }
    pub(super) fn current_compare(&self) -> bool {
        self.comparison.snapshots.as_ref().is_some_and(|pair| {
            self.dual
                && pair.iter().enumerate().all(|(i, token)| {
                    self.panes[i]
                        .tab()
                        .listing
                        .as_ref()
                        .is_some_and(|l| Arc::ptr_eq(&l.snapshot, token))
                })
        })
    }
    pub(crate) fn diff_label(&self, id: PaneId, path: &Path) -> Option<&'static str> {
        if id == PaneId::Results || !self.current_compare() {
            return None;
        }
        Some(tr(match self.comparison.marks.get(path)? {
            Diff::Only => "独有",
            Diff::Newer => "较新",
            Diff::Older => "较旧",
            Diff::Size => "大小",
            Diff::Type => "类型",
            Diff::Case => "大小写",
            Diff::Content => "内容差异",
            Diff::Unknown => "未核实",
        }))
    }
    pub(super) fn toggle_compare(&mut self, cx: &mut Context<Self>) {
        if self.current_compare() {
            self.clear_compare(cx);
        } else {
            self.compare_dirs(Mode::Quick, cx);
        }
    }

    pub(super) fn clear_compare(&mut self, cx: &mut Context<Self>) {
        if self.comparison.snapshots.is_some() {
            self.comparison.clear();
            self.show_file_message(tr("比较已关闭").into(), cx);
        }
    }

    pub(super) fn compare_dirs(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if !self.pair_ready() {
            self.shell_menu_feedback(tr("请先在双栏打开普通目录"), cx);
            return;
        }
        let (Some(a), Some(b)) = (&self.panes[0].tab().listing, &self.panes[1].tab().listing)
        else {
            return;
        };
        if a.directory.skipped + b.directory.skipped > 0 {
            self.shell_menu_feedback(tr("目录读取不完整, 无法比较"), cx);
            return;
        }
        self.comparison.clear();
        self.comparison.snapshots = Some([a.snapshot.clone(), b.snapshot.clone()]);
        let (a, b) = (a.directory.entries.clone(), b.directory.entries.clone());
        let flag = Arc::new(AtomicBool::new(false));
        self.comparison.running = Some(flag.clone());
        let generation = flag.clone();
        let platform = self.browser.platform.clone();
        self.show_file_message(tr("正在比较目录").into(), cx);
        let task = cx.background_spawn(async move {
            xfm_filesystem::compare::compare(platform.as_ref(), &a, &b, mode, &flag)
        });
        cx.spawn(async move |v, cx| {
            let Ok(marks) = task.await else { return };
            let _ = v.update(cx, |v, cx| {
                if !v.current_compare()
                    || !v
                        .comparison
                        .running
                        .as_ref()
                        .is_some_and(|g| Arc::ptr_eq(g, &generation))
                {
                    return;
                }
                v.comparison.running = None;
                let label =
                    xfm_core::i18n::render("双栏差异或未核实项: {}", &[marks.len().to_string()]);
                v.comparison.marks = marks;
                v.show_file_message(label, cx)
            });
        })
        .detach();
    }
    pub(super) fn select_diffs(&mut self, cx: &mut Context<Self>) {
        if !self.pair_ready() || !self.current_compare() || self.comparison.running.is_some() {
            self.shell_menu_feedback(tr("请先完成目录比较"), cx);
            return;
        }
        for p in &mut self.panes[..2] {
            let tab = p.tab_mut();
            if let Some(l) = &tab.listing {
                tab.selection.clear();
                tab.selection.add(l.paths().filter(|path| {
                    self.comparison
                        .marks
                        .get(*path)
                        .is_some_and(|diff| *diff != Diff::Unknown)
                }));
            }
        }
        cx.notify()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_a_comparison_cancels_work_and_keeps_linked_browsing() {
        let flag = Arc::new(AtomicBool::new(false));
        let mut state = State {
            link: Some(Link {
                ids: [1, 2],
                roots: ["left".into(), "right".into()],
                waiting: None,
            }),
            snapshots: Some([Arc::new(()), Arc::new(())]),
            running: Some(flag.clone()),
            marks: HashMap::from([(PathBuf::from("left/file"), Diff::Only)]),
        };
        state.clear();
        assert!(flag.load(Ordering::Relaxed));
        assert!(state.running.is_none());
        assert!(state.snapshots.is_none());
        assert!(state.marks.is_empty());
        assert!(state.link.is_some());
    }
}
