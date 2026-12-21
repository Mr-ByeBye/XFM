use std::{cmp::Ordering, ffi::OsStr};

use serde::{Deserialize, Serialize};

use crate::{Directory, Entry, Kind, NameFilter};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    Name,
    Size,
    Kind,
    Modified,
    Extension,
    Created,
    Accessed,
    Attributes,
    Parent,
    Dimensions,
    Duration,
    LinkTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
    pub show_hidden: bool,
    pub extra: SortOptions,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            descending: false,
            show_hidden: false,
            extra: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct SortOptions {
    pub then: [Option<(SortKey, bool)>; 2],
    pub group: Option<SortKey>,
}

impl Sort {
    pub fn rank(self, key: SortKey) -> Option<(usize, bool)> {
        if key == self.key {
            return Some((1, self.descending));
        }
        self.extra
            .then
            .iter()
            .enumerate()
            .find_map(|(i, v)| v.filter(|(k, _)| *k == key).map(|(_, d)| (i + 2, d)))
    }
    pub fn select_key(&mut self, key: SortKey, extend: bool) {
        if !extend || key == self.key {
            if !extend {
                self.extra.then = [None; 2]
            }
            self.descending = self.key == key && !self.descending;
            self.key = key;
        } else if let Some((_, d)) = self
            .extra
            .then
            .iter_mut()
            .flatten()
            .find(|(k, _)| *k == key)
        {
            *d = !*d;
        } else {
            let i = usize::from(self.extra.then[0].is_some());
            self.extra.then[i] = Some((key, false));
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroupBucket {
    Folder,
    Initial(char),
    Type(String),
    Size(u8),
    Date(std::cmp::Reverse<chrono::NaiveDate>),
    Other,
}
impl Entry {
    pub fn bucket(&self, key: SortKey) -> GroupBucket {
        use GroupBucket::*;
        if self.kind == Kind::Directory && matches!(key, SortKey::Kind | SortKey::Size) {
            return Folder;
        }
        match key {
            SortKey::Name => self
                .name
                .to_string_lossy()
                .chars()
                .next()
                .map(|c| Initial(c.to_ascii_uppercase()))
                .unwrap_or(Other),
            SortKey::Kind => self
                .extension
                .as_ref()
                .map(|s| Type(s.to_string_lossy().to_uppercase()))
                .unwrap_or(Other),
            SortKey::Size => self
                .size
                .map(|n| Size([1, 1 << 20, 100 << 20, 1 << 30].partition_point(|v| *v <= n) as u8))
                .unwrap_or(Other),
            SortKey::Modified | SortKey::Created => {
                let time = if key == SortKey::Modified {
                    self.modified
                } else {
                    self.details.created
                };
                time.map(|t| {
                    Date(std::cmp::Reverse(
                        chrono::DateTime::<chrono::Local>::from(t).date_naive(),
                    ))
                })
                .unwrap_or(Other)
            }
            _ => Other,
        }
    }
}
impl Directory {
    pub fn ordered(&self, sort: Sort) -> Vec<usize> {
        self.filtered_order(sort, &NameFilter::default())
    }

    pub fn filtered_order(&self, sort: Sort, filter: &NameFilter) -> Vec<usize> {
        let mut indices = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                ((sort.show_hidden || !entry.hidden) && filter.matches(&entry.name)).then_some(i)
            })
            .collect::<Vec<_>>();
        self.sort_indices(&mut indices, sort, |_| None);
        indices
    }

    pub fn sort_indices(
        &self,
        indices: &mut [usize],
        sort: Sort,
        folder_size: impl Fn(usize) -> Option<u64>,
    ) {
        indices.sort_unstable_by(|&a, &b| {
            compare(&self.entries[a], &self.entries[b], sort, || {
                (folder_size(a), folder_size(b))
            })
        });
        if let Some(key) = sort.extra.group {
            // 分组是稳定的最外层排序, 组内保留已计算的多列顺序
            indices.sort_by_cached_key(|&i| self.entries[i].bucket(key));
        }
    }
}

fn compare(
    a: &Entry,
    b: &Entry,
    sort: Sort,
    sizes: impl Fn() -> (Option<u64>, Option<u64>),
) -> Ordering {
    let dir_order = (b.kind == Kind::Directory).cmp(&(a.kind == Kind::Directory));
    let by_name = || compare_names_naturally(&a.name, &b.name);
    let by = |key, descending| {
        let direction = |order: Ordering| {
            if descending { order.reverse() } else { order }
        };
        match key {
            SortKey::Dimensions | SortKey::Duration | SortKey::LinkTarget => Ordering::Equal,
            SortKey::Name => direction(by_name()),
            SortKey::Size => {
                let (left, right) = sizes();
                optional(a.size.or(left), b.size.or(right), direction)
            }
            SortKey::Modified => optional(a.modified, b.modified, direction),
            SortKey::Created => optional(a.details.created, b.details.created, direction),
            SortKey::Accessed => optional(a.details.accessed, b.details.accessed, direction),
            SortKey::Attributes => optional(a.details.attributes, b.details.attributes, direction),
            SortKey::Parent => direction(a.path.parent().cmp(&b.path.parent())),
            SortKey::Extension => direction(match (&a.extension, &b.extension) {
                (Some(a), Some(b)) => compare_names_naturally(a, b),
                (a, b) => a.is_some().cmp(&b.is_some()),
            }),
            SortKey::Kind => direction(
                a.kind
                    .cmp(&b.kind)
                    .then_with(|| a.symlink.cmp(&b.symlink))
                    .then_with(|| match (&a.extension, &b.extension) {
                        (Some(a), Some(b)) => compare_names_naturally(a, b),
                        (a, b) => a.is_some().cmp(&b.is_some()),
                    }),
            ),
        }
    };
    dir_order
        .then_with(|| by(sort.key, sort.descending))
        .then_with(|| {
            sort.extra
                .then
                .into_iter()
                .flatten()
                .map(|(k, d)| by(k, d))
                .find(|o| !o.is_eq())
                .unwrap_or(Ordering::Equal)
        })
        .then_with(by_name)
        .then_with(|| a.name.cmp(&b.name))
        .then_with(|| a.path.cmp(&b.path))
}

fn optional<T: Ord>(
    a: Option<T>,
    b: Option<T>,
    direction: impl Fn(Ordering) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => direction(a.cmp(&b)),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

pub fn compare_names_naturally(a: &OsStr, b: &OsStr) -> Ordering {
    // ASCII 数字按有效位比较,无须把原生文件名转成 UTF-8 或解析成有限宽度整数.
    let mut a = a.as_encoded_bytes();
    let mut b = b.as_encoded_bytes();
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let a_end = a.iter().take_while(|byte| byte.is_ascii_digit()).count();
            let b_end = b.iter().take_while(|byte| byte.is_ascii_digit()).count();
            let (a_digits, a_rest) = a.split_at(a_end);
            let (b_digits, b_rest) = b.split_at(b_end);
            a = a_rest;
            b = b_rest;
            let a_value = &a_digits[a_digits.iter().take_while(|&&byte| byte == b'0').count()..];
            let b_value = &b_digits[b_digits.iter().take_while(|&&byte| byte == b'0').count()..];
            a_value
                .len()
                .cmp(&b_value.len())
                .then_with(|| a_value.cmp(b_value))
                .then_with(|| a_digits.len().cmp(&b_digits.len()))
        } else {
            a = &a[1..];
            b = &b[1..];
            x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

#[test]
fn shift_sort_keeps_three_priorities_and_resets() {
    let mut s = Sort::default();
    s.select_key(SortKey::Size, true);
    s.select_key(SortKey::Size, true);
    s.select_key(SortKey::Created, true);
    s.select_key(SortKey::Modified, true);
    assert_eq!(s.rank(SortKey::Name), Some((1, false)));
    assert_eq!(s.rank(SortKey::Size), Some((2, true)));
    assert_eq!(s.rank(SortKey::Modified), Some((3, false)));
    assert_eq!(s.rank(SortKey::Created), None);
    s.select_key(SortKey::Size, false);
    assert_eq!(s.rank(SortKey::Name), None);
    assert_eq!(s.extra.then, [None; 2]);
}
