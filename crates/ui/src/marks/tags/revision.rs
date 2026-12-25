use super::*;
use xfm_core::QuickTools;

pub(super) enum Revision<'a> {
    Rename(String, &'a str, u8),
    Delete(&'a HashSet<String>),
}

impl Revision<'_> {
    fn matches(&self, tag: &str) -> bool {
        let key = tag.to_lowercase();
        match self {
            Self::Rename(old, ..) => *old == key,
            Self::Delete(keys) => keys.contains(&key),
        }
    }

    fn touches(&self, tags: &[String]) -> bool {
        tags.iter().any(|n| self.matches(n))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Impact {
    pub items: usize,
    pub searches: usize,
}

#[derive(Default)]
pub(super) struct Batch {
    pub selected: HashSet<String>,
    pub confirmation: Option<Impact>,
}

impl Batch {
    pub fn toggle(&mut self, key: String) {
        if self.confirmation.is_none() && !self.selected.remove(&key) {
            self.selected.insert(key);
        }
    }

    pub fn impact(&self, marks: &Marks, tools: &QuickTools) -> Impact {
        let change = Revision::Delete(&self.selected);
        Impact {
            items: marks
                .items
                .values()
                .filter(|m| change.touches(&m.tags))
                .count(),
            searches: tools
                .searches
                .iter()
                .filter(|(_, c)| change.touches(&c.tags))
                .count(),
        }
    }
}

impl Marks {
    // 批量操作只更新一次每个受影响的项目, 保留名称颜色, 置顶及其他标签
    pub(super) fn revise(&mut self, tools: &mut QuickTools, change: Revision<'_>) {
        let replacement = match &change {
            Revision::Rename(_, name, color) => Some((*name, *color)),
            Revision::Delete(_) => None,
        };
        let updates: Vec<_> = self
            .items
            .iter()
            .filter(|(_, m)| change.touches(&m.tags))
            .map(|(path, m)| {
                let mut mark = m.clone();
                mark.tags = m
                    .tags
                    .iter()
                    .filter_map(|n| {
                        if change.matches(n) {
                            replacement.map(|(v, _)| v.to_owned())
                        } else {
                            Some(n.clone())
                        }
                    })
                    .collect();
                (path.clone(), mark)
            })
            .collect();
        for (path, mark) in updates {
            self.set(path, mark);
        }
        tools.tags.retain_mut(|(n, c)| {
            if !change.matches(n) {
                return true;
            }
            if let Some((name, color)) = replacement {
                *n = name.to_owned();
                *c = color;
                true
            } else {
                false
            }
        });
        // 去掉已保存搜索中的部分条件会扩大搜索范围, 保持与单个删除相同的处理
        tools.searches.retain_mut(|(_, criteria)| {
            for tag in &mut criteria.tags {
                if change.matches(tag) {
                    let Some((name, _)) = replacement else {
                        return false;
                    };
                    *tag = name.to_owned();
                }
            }
            true
        });
        if self.brush.as_ref().is_some_and(|n| change.matches(n)) {
            self.brush = replacement.map(|(n, _)| n.to_owned());
        }
        self.hover = None;
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfm_core::SearchCriteria;

    #[test]
    fn batch_delete_counts_each_item_once_and_keeps_other_marks() {
        let mut marks = Marks {
            brush: Some("Blue".into()),
            ..Default::default()
        };
        let first = Path::new("one/a");
        let second = Path::new("two/b");
        marks.set(
            first.into(),
            Mark {
                tags: vec!["Red".into(), "BLUE".into(), "keep".into()].into(),
                pinned: true,
                color: TabColor::Purple,
            },
        );
        marks.set(
            second.into(),
            Mark {
                tags: vec!["red".into()].into(),
                ..Default::default()
            },
        );
        let mut tools = QuickTools {
            tags: vec![
                ("Red".into(), 0),
                ("Blue".into(), 5),
                ("keep".into(), 3),
                ("unused".into(), 4),
            ],
            searches: vec![
                (
                    "both".into(),
                    SearchCriteria {
                        tags: vec!["Red".into(), "blue".into()],
                        ..Default::default()
                    },
                ),
                (
                    "other".into(),
                    SearchCriteria {
                        tags: vec!["keep".into()],
                        ..Default::default()
                    },
                ),
            ],
            ..Default::default()
        };
        let mut batch = Batch::default();
        for n in ["red", "blue", "unused", "keep", "keep"] {
            batch.toggle(n.into());
        }
        let before = tools.clone();
        let impact = batch.impact(&marks, &tools);
        assert_eq!(
            impact,
            Impact {
                items: 2,
                searches: 1
            }
        );
        batch.confirmation = Some(impact);
        batch.toggle("keep".into());
        assert_eq!(tools, before);
        assert_eq!(marks.get(first).tags.len(), 3);
        marks.revise(&mut tools, Revision::Delete(&batch.selected));
        assert_eq!(tools.tags, [("keep".into(), 3)]);
        assert_eq!(tools.searches, before.searches[1..]);
        assert_eq!(marks.get(first).tags.as_ref(), ["keep"]);
        assert_eq!(marks.get(first).color, TabColor::Purple);
        assert!(marks.get(first).pinned && marks.has_tags_in(Path::new("one")));
        assert!(!marks.has_tags_in(Path::new("two")));
        assert_eq!(marks.counts.len(), 1);
        assert_eq!(marks.pins.tags[first], "keep");
        assert!(marks.brush.is_none());
        assert_eq!(marks.saved().len(), 1);
    }
}
