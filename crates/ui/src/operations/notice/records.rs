//! 一次操作一个批次. 只保留可展示的文本, 不持有任务或文件句柄
use super::*;
use gpui::SharedString;
use xfm_core::tr;
use xfm_filesystem::operation_display_path;

pub(super) const BATCH_LIMIT: usize = 64;
const BYTE_LIMIT: usize = 1024 * 1024;
const ROW_LIMIT: usize = 2048;

#[derive(Clone, Default)]
pub(in crate::operations) struct Review {
    pub(super) batch: usize,
    pub(super) index: usize,
    pub(super) at: SharedString,
    pub(super) failed: bool,
    pub(super) action: SharedString,
    pub(super) name: SharedString,
    pub(super) reason: SharedString,
    pub(super) group: SharedString,
    pub(super) details: SharedString,
    pub(super) retry: Option<(PathBuf, CreationDraft)>,
}

fn leaf(path: &Path) -> SharedString {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
        .into()
}

impl Review {
    pub(super) fn bytes(&self) -> usize {
        let draft = self
            .retry
            .as_ref()
            .map_or(0, |(dir, d)| dir.capacity() + d.source.capacity());
        std::mem::size_of::<Self>()
            + 192
            + draft
            + self.details.len()
            + self.at.len()
            + self.action.len()
            + self.group.len()
            + self.name.len()
            + self.reason.len()
    }
    pub(super) fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let fields = [
            &self.name,
            &self.action,
            &self.reason,
            &self.at,
            &self.group,
            &self.details,
        ];
        query.split_whitespace().all(|term| {
            fields
                .iter()
                .any(|s| s.contains(term) || s.to_lowercase().contains(term))
        })
    }
    fn subject(&mut self, error: &OperationError) {
        self.name = leaf(&error.path);
        self.reason = brief_reason(error).into();
        let path = operation_display_path(&error.path);
        if !path.is_empty() && !self.details.contains(path.as_ref()) {
            self.details = format!("{}\n{}", path, self.details).into();
        }
    }
}

impl FileNotice {
    pub(in crate::operations) fn warning(text: String) -> Self {
        let mut notice = Self::finished(text);
        notice.review = Some(Rc::new(Review {
            details: notice.text.clone(),
            reason: notice.text.clone(),
            action: tr("其他").into(),
            ..Default::default()
        }));
        notice
    }
    pub(in crate::operations) fn error(summary: String, details: String) -> Self {
        let mut notice = Self::finished(summary);
        notice.failed = true;
        notice.review = Some(Rc::new(Review {
            failed: true,
            details: details.into(),
            reason: notice.text.clone(),
            action: tr("其他").into(),
            ..Default::default()
        }));
        notice
    }
    pub(in crate::operations) fn with_action(mut self, action: &'static str) -> Self {
        if let Some(r) = &mut self.review {
            Rc::make_mut(r).action = action.into();
        }
        self
    }
    pub(in crate::operations) fn with_task_details(
        mut self,
        running: &Running,
        result: &Result<Report, OperationError>,
        excluded: usize,
        history_warning: bool,
    ) -> Self {
        let (skips, omitted) = running.task.take_review();
        if self.review.is_none() && !skips.is_empty() {
            self = Self::warning(self.text.to_string());
        }
        let Some(review) = &mut self.review else {
            return self;
        };
        let r = Rc::make_mut(review);
        r.action = running.title.clone().into();
        if let Err(error) = result
            && !cancelled_cleanly(error)
        {
            r.subject(error)
        } else if let Some(path) = &running.affected {
            r.name = leaf(path);
        }
        let group = running
            .affected
            .as_deref()
            .map(leaf)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| r.action.clone());
        r.group = group.clone();
        if omitted > 0 {
            let hint = xfm_core::i18n::render(
                "另有 {count} 项跳过, 未保留逐项路径",
                &[omitted.to_string()],
            );
            r.details = format!("{}\n{hint}", r.details).into()
        }
        let reason = if running.creation_draft.is_some() {
            tr("名称已存在")
        } else {
            tr("已跳过")
        };
        for (source, target) in skips {
            let src = operation_display_path(&source);
            let details = if target.as_os_str().is_empty() {
                format!("{reason}\n{src}")
            } else {
                format!(
                    "{reason}\n{}  {src}\n{}  {}",
                    tr("来源"),
                    tr("目标"),
                    operation_display_path(&target)
                )
            };
            self.more.push(Review {
                action: r.action.clone(),
                group: group.clone(),
                name: leaf(&source),
                reason: reason.into(),
                details: details.into(),
                ..Default::default()
            });
        }
        if !self.more.is_empty()
            && result.is_ok()
            && !r.failed
            && !history_warning
            && omitted == 0
            && excluded == 0
        {
            // 完整明细替代计数行, 详情仍保留任务总计
            let mut first = self.more.remove(0);
            first.details = format!("{}\n{}", first.details, r.details).into();
            *r = first;
        }
        self
    }
}

#[derive(Default)]
pub(in crate::operations) struct NoticeHistory {
    pub(super) next_id: usize,
    pub(super) recent: VecDeque<Rc<Review>>,
    undo: Vec<Rc<Review>>,
    pub(super) version: usize,
    pub(super) panel: Option<(
        gpui::AnyWindowHandle,
        gpui::WeakEntity<super::panel::NoticePanel>,
    )>,
}
impl NoticeHistory {
    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub(super) fn insert(&mut self, notice: &mut FileNotice) {
        let Some(first) = notice.review.as_mut() else {
            return;
        };
        let at: SharedString = chrono::Local::now().format("%H:%M:%S").to_string().into();
        let r = Rc::make_mut(first);
        r.at = at.clone();
        r.batch = notice.id;
        let mut cost = r.bytes();
        if cost > BYTE_LIMIT {
            // 超长恢复信息仍可从当前提示完整查看, 不截断原始路径
            notice.more.clear();
            return;
        }
        let mut extra = std::mem::take(&mut notice.more);
        let mut n = 0;
        for item in &mut extra {
            item.at = at.clone();
            item.batch = notice.id;
            item.index = n + 1;
            if cost + item.bytes() > BYTE_LIMIT {
                break;
            }
            cost += item.bytes();
            n += 1;
        }
        if n < extra.len() {
            let msg = tr("明细超过保留上限, 部分路径未记录");
            r.details = format!("{}\n{msg}", r.details).into();
            cost += msg.len() + 1;
            if cost > BYTE_LIMIT && n == 0 {
                return;
            }
            if cost > BYTE_LIMIT && n > 0 {
                n -= 1;
                cost -= extra[n].bytes()
            }
        }
        let mut bytes = self
            .recent
            .iter()
            .chain(&self.undo)
            .map(|r| r.bytes())
            .sum::<usize>()
            + cost;
        let mut groups = 1 + self
            .recent
            .iter()
            .chain(&self.undo)
            .map(|r| r.batch)
            .collect::<std::collections::HashSet<_>>()
            .len();
        if bytes > BYTE_LIMIT
            || groups > BATCH_LIMIT
            || self.recent.len() + self.undo.len() + n + 1 > ROW_LIMIT
        {
            self.undo.clear();
            bytes = self.recent.iter().map(|r| r.bytes()).sum::<usize>() + cost;
            groups = 1 + self
                .recent
                .iter()
                .enumerate()
                .filter(|(i, r)| *i == 0 || self.recent[*i - 1].batch != r.batch)
                .count();
        }
        while bytes > BYTE_LIMIT || groups > BATCH_LIMIT || self.recent.len() + n + 1 > ROW_LIMIT {
            let Some(batch) = self.recent.back().map(|r| r.batch) else {
                break;
            };
            while let Some(old) = self.recent.pop_back_if(|r| r.batch == batch) {
                bytes -= old.bytes()
            }
            groups -= 1;
        }
        for item in extra.into_iter().take(n).rev() {
            self.recent.push_front(Rc::new(item))
        }
        self.recent.push_front(first.clone());
        self.version = self.version.wrapping_add(1);
    }
    pub(super) fn restore(&mut self) {
        self.recent.extend(self.undo.drain(..));
        self.recent
            .make_contiguous()
            .sort_unstable_by_key(|r| (std::cmp::Reverse(r.batch), r.index));
        self.version = self.version.wrapping_add(1);
    }
}
impl Operations {
    pub(super) fn clear_reviews(&mut self, selected: &[Rc<Review>]) {
        let ids: std::collections::HashSet<_> = selected.iter().map(Rc::as_ptr).collect();
        let matches = |item: &Rc<Review>| ids.contains(&Rc::as_ptr(item));
        let h = &mut self.notices;
        h.undo.clear();
        h.recent.retain(|r| {
            if matches(r) {
                h.undo.push(r.clone());
                false
            } else {
                true
            }
        });
        h.version = h.version.wrapping_add(1);
        if self
            .message
            .as_ref()
            .and_then(|n| n.review.as_ref())
            .is_some_and(matches)
        {
            self.message = None
        }
        if self
            .queue
            .failure_notice
            .as_ref()
            .and_then(|n| n.review.as_ref())
            .is_some_and(matches)
        {
            self.queue.collapse_failure()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn batch(ops: &mut Operations, n: usize) {
        let mut note = FileNotice::warning("first".to_owned());
        note.more = (1..n)
            .map(|i| Review {
                name: format!("IMG_{i}.JPG").into(),
                reason: "busy".into(),
                action: "move".into(),
                details: format!("A/folder/{i} -> B/file | 32").into(),
                ..Default::default()
            })
            .collect();
        ops.record_notice(note);
    }
    #[test]
    fn search_across_fields_clear_and_restore_a_subset_without_touching_new_arrivals() {
        let mut ops = Operations::default();
        batch(&mut ops, 4);
        let item = ops.notices.recent[2].clone();
        assert!(item.matches("img_2.jpg folder move 32 busy"));
        assert!(!item.matches("img_3"));
        ops.clear_reviews(std::slice::from_ref(&item));
        assert!(ops.notices.can_undo());
        assert_eq!(ops.notices.recent.len(), 3);
        batch(&mut ops, 4);
        ops.notices.restore();
        assert_eq!(ops.notices.recent.len(), 8);
        assert!(Rc::ptr_eq(&item, &ops.notices.recent[6]));
        assert!(!Rc::ptr_eq(&item, &ops.notices.recent[2]));
        assert!(!ops.notices.can_undo());
    }
    #[test]
    fn limits_expire_whole_batches_and_include_the_undo_buffer() {
        let mut ops = Operations::default();
        batch(&mut ops, 500);
        let seen = ops.notices.recent.iter().cloned().collect::<Vec<_>>();
        ops.clear_reviews(&seen);
        for _ in 0..8 {
            batch(&mut ops, 500)
        }
        let h = &ops.notices;
        assert!(h.recent.len() <= ROW_LIMIT);
        assert!(!h.recent.is_empty());
        assert!(h.recent.len().is_multiple_of(500));
        assert!(
            h.recent
                .iter()
                .chain(&h.undo)
                .map(|r| r.bytes())
                .sum::<usize>()
                <= BYTE_LIMIT
        );
        assert!(!h.can_undo());
        for _ in 0..5 {
            ops.record_notice(FileNotice::error("x".into(), "a".repeat(BYTE_LIMIT / 3)))
        }
        assert_eq!(ops.notices.recent.len(), 2);
        ops.record_notice(FileNotice::error("x".into(), "z".repeat(BYTE_LIMIT)));
        assert_eq!(ops.notices.recent.len(), 2);
        assert_eq!(
            ops.notice().unwrap().review.as_ref().unwrap().details.len(),
            BYTE_LIMIT
        );
    }
}
