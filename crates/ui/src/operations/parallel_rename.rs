//! 传输仍独占主任务槽.另允许一个有独立撤销凭据的改名任务, 提交期间不切换队首.
use super::*;
use std::collections::BTreeSet;
use xfm_filesystem::TaskControl;

const BUSY: &str = "名称与传输中的源或目标重叠, 请等待传输结束";

impl Operations {
    pub(super) fn can_rename(&self) -> bool {
        !self.batch_running
            && !self.checking_delete
            && !self.close_after
            && !self.queue.preparing
            && self.queue.failed.is_none()
            && self.running.as_ref().is_none_or(|job| {
                !job.cancelling
                    && !job.waiting
                    && self
                        .queue
                        .current
                        .as_ref()
                        .is_some_and(|item| matches!(item.operation, Operation::Copy { .. }))
            })
    }

    pub(super) fn reserved_transfers(&self) -> Vec<Operation> {
        self.queue
            .current
            .iter()
            .chain(&self.queue.waiting)
            .map(|item| item.operation.clone())
            .collect()
    }
}

// 仅做保守的组件比较.不在 UI 线程枚举目录, 也不为无关的本地改名访问 NAS.
fn key(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_owned();
    };
    #[cfg(windows)]
    let text = text
        .strip_prefix(r"\\?\UNC\")
        .map(|unc| format!(r"\\{unc}"))
        .unwrap_or_else(|| text.strip_prefix(r"\\?\").unwrap_or(text).to_owned());
    PathBuf::from(text.to_uppercase())
}

#[derive(Default)]
pub(super) struct Protected {
    roots: BTreeSet<PathBuf>,
    unknown: bool,
}

impl Protected {
    pub(super) fn new(jobs: Vec<Operation>) -> Self {
        let mut result = Self::default();
        for job in jobs {
            let mut reserve = |src: &Path, parent: &Path| {
                result.roots.insert(key(src));
                if let Some(name) = src.file_name() {
                    result.roots.insert(key(&parent.join(name)));
                } else {
                    result.unknown = true;
                }
            };
            match job {
                Operation::Copy { sources, parent } => {
                    for src in sources {
                        reserve(&src, &parent);
                    }
                }
                Operation::Move(plan) => {
                    for src in plan.paths() {
                        reserve(src, &plan.parent);
                    }
                }
                _ => result.unknown = true,
            }
        }
        result
    }

    fn overlaps(&self, path: &Path) -> bool {
        let p = key(path);
        p.ancestors().any(|a| {
            self.roots.contains(a)
                || a.file_name().is_some_and(|n| {
                    let name = n.as_encoded_bytes();
                    name.starts_with(b".XFM-COPY-") || name.starts_with(b".XFM-TRANSFER-")
                })
        }) || self
            .roots
            .range(p.clone()..)
            .next()
            .is_some_and(|root| root.starts_with(&p))
    }

    pub(super) fn check(&self, from: &Path, to: &Path) -> Result<(), OperationError> {
        if self.unknown || !self.roots.is_empty() && (self.overlaps(from) || self.overlaps(to)) {
            return Err(OperationError::at(
                xfm_core::tr(BUSY),
                from,
                io::ErrorKind::ResourceBusy.into(),
            ));
        }
        Ok(())
    }
}

impl Workspace {
    pub(super) fn rename_during_copy(
        &mut self,
        source: PathBuf,
        name: OsString,
        stamp: xfm_platform::FileStamp,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.operations.edit.as_ref().map(|e| e.name.clone()) else {
            return;
        };
        let jobs = self.operations.reserved_transfers();
        let platform = self.browser.platform.clone();
        let control = TaskControl::default();
        control.watch_paths(self.marks.paths());
        self.operations.batch_running = true;
        if let Some(parent) = source.parent() {
            self.operations.batch_dirs.insert(parent.to_owned());
        }
        let work = cx.background_spawn(async move {
            let result = Protected::new(jobs)
                .check(&source, &source.with_file_name(&name))
                .and_then(|_| {
                    let ops = platform.file_ops().ok_or_else(|| {
                        OperationError::at(
                            xfm_core::tr("文件操作不可用"),
                            &source,
                            io::ErrorKind::Unsupported.into(),
                        )
                    })?;
                    xfm_filesystem::execute(
                        ops,
                        Operation::Rename {
                            source: source.clone(),
                            name,
                            expected: Some(stamp),
                        },
                        &control,
                        |_| Answer::once(xfm_filesystem::Decision::Cancel),
                    )
                });
            (source, result, control)
        });
        cx.spawn_in(window, async move |weak, cx| {
            let (source, result, control) = work.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.operations.batch_running = false;
                this.operations.batch_dirs.clear();
                let batch = control.take_undo();
                let committed = batch.committed;
                let warning =
                    this.operations
                        .history
                        .record(xfm_core::tr("重命名").into(), batch, committed);
                this.update_marks(control.take_changes(), w, cx);
                match result {
                    Ok(_) => {
                        if this
                            .operations
                            .edit
                            .as_ref()
                            .is_some_and(|edit| edit.name == editor)
                        {
                            this.complete_inline_rename(w, cx);
                        }
                        if let Some(note) = warning {
                            this.publish_file_notice(FileNotice::warning(note), cx);
                        }
                    }
                    Err(e) => {
                        this.show_file_error(e.to_string(), cx);
                        this.inline_rename_failed(&editor, &e, w, cx);
                    }
                }
                this.refresh_renamed(std::slice::from_ref(&source), w, cx);
                this.next_transfer(w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_renamed(
        &mut self,
        paths: &[PathBuf],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for id in [PaneId::Left, PaneId::Right, PaneId::Results] {
            let tab = self.panes[id.index()].tab_mut();
            if id == PaneId::Results && !tab.search.active() {
                continue;
            }
            if tab.search.recursive()
                || paths
                    .iter()
                    .any(|p| shows_parent(tab, p) || tab.path().starts_with(p))
            {
                if tab.navigation.pending().is_some() {
                    tab.watch_dirty = true;
                } else {
                    self.request_directory(id, Intent::Refresh, w, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protects_both_ends_ancestors_and_queued_copies_but_not_siblings() {
        let job = |src: &str, dst: &str| Operation::Copy {
            sources: vec![src.into()],
            parent: dst.into(),
        };
        let protected = Protected::new(vec![
            job("nas/photos", "local/in"),
            job("data/next", "local/out"),
        ]);
        for p in [
            "nas/photos",
            "NAS",
            "nas/photos/image",
            "local/in",
            "local/in/photos/file",
            "data/next",
            "local/out/next",
            "local/in/.xfm-copy-temp/part",
            "local",
        ] {
            assert!(
                protected.check(Path::new(p), Path::new("safe")).is_err(),
                "{p}"
            );
            assert!(
                protected.check(Path::new("safe"), Path::new(p)).is_err(),
                "{p}"
            );
        }
        assert!(
            protected
                .check(Path::new("nas/photos2"), Path::new("local/in/other"))
                .is_ok()
        );
    }
}
