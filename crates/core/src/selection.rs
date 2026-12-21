use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy)]
pub enum SelectionMode {
    Replace,
    Toggle,
    Extend,
    AddRange,
}

#[derive(Clone, Default)]
pub struct Selection {
    paths: Arc<HashSet<PathBuf>>,
    cursor: Option<PathBuf>,
    anchor: Option<PathBuf>,
}

impl Selection {
    /// 后台统计只读快照, 不在每次绘制时复制选中的路径
    pub fn snapshot(&self) -> Arc<HashSet<PathBuf>> {
        self.paths.clone()
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.paths.iter().map(PathBuf::as_path)
    }

    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub fn single_path(&self) -> Option<&Path> {
        if self.len() == 1 {
            self.paths.iter().next().map(PathBuf::as_path)
        } else {
            None
        }
    }

    pub fn cursor(&self) -> Option<&Path> {
        self.cursor.as_deref()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn select<'a, Rows>(&mut self, rows: Rows, row: usize, mode: SelectionMode)
    where
        Rows: IntoIterator<Item = &'a Path>,
        Rows::IntoIter: Clone,
    {
        let rows = rows.into_iter();
        let Some(path) = rows.clone().nth(row) else {
            return;
        };
        self.cursor = Some(path.to_owned());
        match mode {
            SelectionMode::Replace | SelectionMode::Toggle => {
                self.anchor = Some(path.to_owned());
                if matches!(mode, SelectionMode::Replace) {
                    self.paths = Arc::default();
                }
                let paths = Arc::make_mut(&mut self.paths);
                if !paths.remove(path) {
                    paths.insert(path.to_owned());
                }
            }
            SelectionMode::Extend | SelectionMode::AddRange => {
                let anchor = self.anchor.get_or_insert_with(|| path.to_owned());
                let start = rows.clone().position(|item| item == anchor).unwrap_or(row);
                if matches!(mode, SelectionMode::Extend) {
                    self.paths = Arc::default();
                }
                Arc::make_mut(&mut self.paths).extend(
                    rows.skip(start.min(row))
                        .take(start.abs_diff(row) + 1)
                        .map(Path::to_owned),
                );
            }
        }
    }

    pub fn add<'a>(&mut self, paths: impl IntoIterator<Item = &'a Path>) {
        Arc::make_mut(&mut self.paths).extend(paths.into_iter().map(Path::to_owned));
    }

    pub fn retain_visible<'a>(&mut self, paths: impl IntoIterator<Item = &'a Path>) {
        if self.is_empty() && self.cursor.is_none() && self.anchor.is_none() {
            return;
        }
        // 首批列表经常只选中首屏的一项, 找到同一条目后无须再扫描整份目录.
        if let Some(path) = self.single_path()
            && self.cursor.as_deref() == Some(path)
            && self.anchor.as_deref() == Some(path)
        {
            if !paths.into_iter().any(|entry| entry == path) {
                self.clear();
            }
            return;
        }
        let visible: HashSet<_> = paths
            .into_iter()
            .filter(|&path| {
                self.contains(path)
                    || self.cursor.as_deref() == Some(path)
                    || self.anchor.as_deref() == Some(path)
            })
            .collect();
        Arc::make_mut(&mut self.paths).retain(|path| visible.contains(path.as_path()));
        self.cursor = self
            .cursor
            .take()
            .filter(|path| visible.contains(path.as_path()));
        self.anchor = self
            .anchor
            .take()
            .filter(|path| visible.contains(path.as_path()));
    }
}
