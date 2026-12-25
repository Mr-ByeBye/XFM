use super::*;
use std::collections::{HashMap, HashSet};
use xfm_filesystem::{BatchNode, BatchTree};

#[derive(Default, Clone, Copy)]
pub(super) struct Summary {
    pub first: usize,
    pub total: usize,
    pub checked: usize,
    pub changed: usize,
    pub errors: usize,
    pub sample: Option<(usize, usize)>,
    pub start: usize,
    pub end: usize,
}
#[derive(Default)]
pub(super) struct Tree {
    pub roots: Vec<PathBuf>,
    pub scope: BatchScope,
    pub depth: Option<usize>,
    pub removed: HashSet<PathBuf>,
    pub nodes: Vec<BatchNode>,
    pub folded: HashSet<usize>,
    pub summary: Vec<Summary>,
    pub files: usize,
    pub folders: usize,
    pub skipped: usize,
}
impl Tree {
    pub fn eligible(&self) -> usize {
        self.files + self.folders
    }
    pub fn arrange(&self, order: &mut Vec<usize>, mut operation: impl FnMut(&mut Vec<usize>)) {
        if self.scope == BatchScope::Selected {
            operation(order);
            return;
        }
        let mut groups: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for &i in order.iter() {
            groups.entry(self.nodes[i].parent).or_default().push(i);
        }
        for group in groups.values_mut() {
            operation(group);
        }
        let mut stack = groups.remove(&None).unwrap_or_default();
        stack.reverse();
        order.clear();
        while let Some(i) = stack.pop() {
            order.push(i);
            if let Some(group) = groups.remove(&Some(i)) {
                stack.extend(group.into_iter().rev());
            }
        }
    }
    pub fn indices(&self, selection: &BatchSelection, rows: &HashSet<usize>) -> HashSet<usize> {
        let mut result = HashSet::new();
        let mut until = 0;
        for (k, &i) in selection.order.iter().enumerate() {
            if rows.contains(&i) {
                until = self.summary[i].end;
            }
            if k < until {
                result.insert(i);
            }
        }
        result
    }
    fn defaults(&mut self) {
        let multiple = self
            .nodes
            .iter()
            .filter(|n| n.folder && n.parent.is_none())
            .count()
            > 1;
        self.folded = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.folder && (multiple && n.parent.is_none() || self.eligible() > 40 && n.depth > 0)
            })
            .map(|(i, _)| i)
            .collect();
    }
}
impl Batch {
    pub(super) fn install(&mut self, read: BatchTree) {
        let old: HashMap<_, _> = self
            .paths
            .iter()
            .enumerate()
            .map(|(i, path)| (path, i))
            .collect();
        let ranks: HashMap<_, _> = self
            .selection
            .order
            .iter()
            .enumerate()
            .map(|(k, &i)| (i, k))
            .collect();
        let mut selection = BatchSelection {
            order: (0..read.paths.len()).collect(),
            ..Default::default()
        };
        let mut picks = Picks::default();
        self.tree.files = 0;
        self.tree.folders = 0;
        for (i, node) in read.nodes.iter().enumerate() {
            if node.context {
                selection.excluded.insert(i);
            } else if node.folder {
                self.tree.folders += 1;
            } else {
                self.tree.files += 1;
            }
            if let Some(&j) = old.get(&read.paths[i]) {
                if self.selection.excluded.contains(&j)
                    && !self.tree.nodes.get(j).is_some_and(|n| n.context)
                {
                    selection.excluded.insert(i);
                }
                if let Some(manual) = self.selection.manual.get(&j) {
                    selection.manual.insert(i, manual.clone());
                }
                if self.picks.rows.contains(&j) {
                    picks.rows.insert(i);
                }
            }
        }
        self.tree.nodes = read.nodes;
        self.tree.skipped = read.skipped;
        self.tree.arrange(&mut selection.order, |group| {
            group.sort_by_key(|&i| {
                old.get(&read.paths[i])
                    .and_then(|j| ranks.get(j))
                    .copied()
                    .unwrap_or(usize::MAX)
            })
        });
        self.tree.defaults();
        self.picks = picks;
        self.selection = selection;
        self.paths = Arc::new(read.paths);
        self.previous = None;
        self.snapshot = Some(Arc::new(read.snapshot));
        self.location = items::location(&self.tree.roots);
    }
    pub(super) fn refilter(&mut self) {
        self.visible.clear();
        if self.snapshot.is_none() {
            return;
        }
        let tree = &mut self.tree;
        tree.summary = vec![Summary::default(); tree.nodes.len()];
        let mut seq = 0;
        for (k, &i) in self.selection.order.iter().enumerate() {
            let node = tree.nodes[i];
            let total = usize::from(!node.context);
            let checked = usize::from(!self.selection.excluded.contains(&i));
            let row = self.plan.as_ref().and_then(|p| p.rows().get(i));
            let changed = usize::from(row.is_some_and(|r| r.changed));
            let errors = usize::from(row.is_some_and(|r| r.issue.is_some()));
            tree.summary[i] = Summary {
                first: seq + 1,
                total,
                checked,
                changed,
                errors,
                sample: (checked > 0).then_some((i, i)),
                start: k,
                end: k + 1,
            };
            seq += total;
        }
        for &i in self.selection.order.iter().rev() {
            if let Some(parent) = tree.nodes[i].parent {
                let child = tree.summary[i];
                let group = &mut tree.summary[parent];
                group.end = group.end.max(child.end);
                group.total += child.total;
                group.checked += child.checked;
                group.changed += child.changed;
                group.errors += child.errors;
                if let Some((first, last)) = child.sample {
                    group.sample = Some(match group.sample {
                        Some((a, b)) if a == parent => (a, if b == parent { last } else { b }),
                        Some((_, b)) => (first, b),
                        None => (first, last),
                    });
                }
            }
        }
        let mut until = 0;
        for (k, &i) in self.selection.order.iter().enumerate() {
            let s = tree.summary[i];
            if k < until {
                continue;
            }
            if self.plan.is_some()
                && match self.filter {
                    Filter::Changes => s.changed == 0,
                    Filter::Errors => s.errors == 0,
                    Filter::All => false,
                }
            {
                continue;
            }
            self.visible.push(i);
            if self.filter == Filter::All && tree.folded.contains(&i) {
                until = s.end;
            }
        }
        self.picks.restrict(&self.visible);
    }
    pub(super) fn set_checked(&mut self, rows: impl IntoIterator<Item = usize>, include: bool) {
        for i in rows {
            if include && !self.tree.nodes[i].context {
                self.selection.excluded.remove(&i);
            } else {
                self.selection.excluded.insert(i);
            }
        }
    }
    pub(super) fn fold(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.tree.folded.remove(&i) {
            self.tree.folded.insert(i);
        }
        self.filter = Filter::All;
        self.refilter();
        cx.notify();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fold_and_reorder_never_split_a_subtree() {
        let folder = BatchNode {
            folder: true,
            ..Default::default()
        };
        let child = BatchNode {
            parent: Some(0),
            depth: 1,
            ..folder
        };
        let mut tree = Tree {
            scope: BatchScope::Both,
            nodes: vec![
                folder,
                child,
                BatchNode {
                    parent: Some(1),
                    depth: 2,
                    ..Default::default()
                },
                folder,
            ],
            folders: 3,
            files: 1,
            ..Default::default()
        };
        tree.defaults();
        assert_eq!(tree.folded, HashSet::from([0, 3]));
        let mut order = vec![0, 1, 2, 3];
        tree.arrange(&mut order, |s| s.reverse());
        assert_eq!(order, [3, 0, 1, 2]);
        tree.nodes.pop();
        tree.defaults();
        assert!(tree.folded.is_empty());
        tree.files = 42;
        tree.defaults();
        assert_eq!(tree.folded, HashSet::from([1]));
    }
}
