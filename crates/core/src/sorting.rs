use std::{cmp::Ordering, ffi::OsStr};

use serde::{Deserialize, Serialize};

use crate::{Directory, Entry, Kind, NameFilter};

#[derive(Hash, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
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
    Tags,
    GitStatus,
    Owner,
    Rating,
    Comment,
    Keywords,
    Availability,
    Status,
    Links,
    FontName,
    ParentName,
    Grandparent,
    RelativePath,
    FullPath,
    Stem,
    ExtAll,
    PathLength,
    ShortName,
    Bytes,
    Kib,
    SizeBar,
    Allocated,
    AllocatedBytes,
    AllocatedKib,
    AllocatedBar,
    FileCount,
    DirCount,
    AllFiles,
    AllDirs,
    Unpacked,
    Ratio,
    ModifiedDay,
    ModifiedClock,
    ModifiedAge,
    ModifiedBar,
    CreatedDay,
    CreatedClock,
    CreatedBar,
    AccessDay,
    AccessClock,
    Product,
    ProductVersion,
    Company,
    Description,
    Version,
    Copyright,
    Signer,
    Title,
    Author,
    Pages,
    Subject,
    Category,
    LastAuthor,
    Saved,
    DocCreated,
    EditTime,
    Creator,
    Producer,
    Artist,
    Album,
    AlbumArtist,
    Track,
    Genre,
    Year,
    Bitrate,
    SampleRate,
    AudioDepth,
    AudioCodec,
    Channels,
    Bpm,
    Composer,
    Conductor,
    Publisher,
    Disc,
    InitialKey,
    Compilation,
    ReleaseDate,
    EncodedBy,
    Protected,
    VideoCodec,
    Fourcc,
    Fps,
    VideoRate,
    Hdr,
    VideoDepth,
    VideoStreams,
    AudioStreams,
    SubtitleStreams,
    VideoLang,
    AudioLang,
    SubtitleLang,
    AllLang,
    Director,
    Recorded,
    Station,
    Episode,
    Broadcast,
    Width,
    Height,
    Aspect,
    AspectGroup,
    Depth,
    DpiX,
    DpiY,
    Orientation,
    ColorSpace,
    Taken,
    Camera,
    Maker,
    Lens,
    LensMaker,
    Iso,
    Aperture,
    Exposure,
    ExposureBias,
    ExposureMode,
    Shutter,
    Focal,
    FocalEq,
    Distance,
    Contrast,
    DigitalZoom,
    WhiteBalance,
    Metering,
    Sharpness,
    Flash,
    Saturation,
    Latitude,
    Longitude,
    Altitude,
    GpsTime,
    Blake3,
    Crc32,
    Md5,
    Sha1,
    Sha256,
    Sha512,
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
    pub folders: FolderOrder,
    pub lexical: bool,
    pub case_sensitive: bool,
    pub trim: bool,
    pub split_extension: bool,
    pub folder_names: bool,
    pub empty_first: bool,
    pub append_new: bool,
    pub manual: bool,
    pub then: [Option<(SortKey, bool)>; 2],
    pub group: Option<SortKey>,
    pub group_reverse: bool,
    pub group_folders: bool,
    pub group_month: bool,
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroupRank {
    Folders,
    Forward(GroupBucket),
    Backward(std::cmp::Reverse<GroupBucket>),
    Other,
}
impl SortOptions {
    pub fn group_rank(self, entry: &Entry) -> Option<GroupRank> {
        let key = self.group?;
        if self.group_folders && entry.kind == Kind::Directory {
            return Some(GroupRank::Folders);
        }
        let mut bucket = entry.bucket(key);
        if self.group_month
            && let GroupBucket::Date(ref mut date) = bucket
        {
            use chrono::Datelike;
            date.0 = date.0.with_day(1).unwrap_or(date.0);
        }
        Some(match bucket {
            GroupBucket::Folder => GroupRank::Folders,
            GroupBucket::Other => GroupRank::Other,
            b if self.group_reverse => GroupRank::Backward(std::cmp::Reverse(b)),
            b => GroupRank::Forward(b),
        })
    }
}
impl Entry {
    pub fn bucket(&self, key: SortKey) -> GroupBucket {
        use GroupBucket::*;
        if self.kind == Kind::Directory && matches!(key, SortKey::Kind | SortKey::Size) {
            return Folder;
        }
        match key {
            SortKey::Name => self
                .name()
                .to_string_lossy()
                .chars()
                .next()
                .map(|c| Initial(c.to_ascii_uppercase()))
                .unwrap_or(Other),
            SortKey::Kind => self
                .extension()
                .map(|s| Type(s.to_string_lossy().to_uppercase()))
                .unwrap_or(Other),
            SortKey::Size => self
                .size
                .map(|n| Size([1, 1 << 20, 100 << 20, 1 << 30].partition_point(|v| *v <= n) as u8))
                .unwrap_or(Other),
            SortKey::Modified | SortKey::Created | SortKey::Accessed => {
                let time = match key {
                    SortKey::Modified => self.modified,
                    SortKey::Created => self.details.created,
                    _ => self.details.accessed,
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
        self.filtered_order_with(sort, filter, |_| {})
    }

    // 一次顺序访问完成筛选和可见项统计, 避免排序后再按离散下标回读大目录
    pub fn filtered_order_with(
        &self,
        sort: Sort,
        filter: &NameFilter,
        mut visible: impl FnMut(&Entry),
    ) -> Vec<usize> {
        let unfiltered = filter.is_empty();
        let mut indices = Vec::with_capacity(if unfiltered { self.entries.len() } else { 0 });
        for (i, entry) in self.entries.iter().enumerate() {
            if (sort.show_hidden || !entry.hidden) && (unfiltered || filter.matches(entry.name())) {
                visible(entry);
                indices.push(i);
            }
        }
        self.sort_indices(&mut indices, sort, |_| None);
        indices
    }

    pub fn sort_indices(
        &self,
        indices: &mut [usize],
        sort: Sort,
        folder_size: impl Fn(usize) -> Option<u64>,
    ) {
        // APFS 的枚举次序往往与名称差异较大. 大目录排序时只借用名称,
        // 避免在每次比较中重复拆解两条路径. 稀疏筛选沿用按需读取
        #[cfg(target_os = "macos")]
        let names = (sort.key == SortKey::Name
            && !sort.extra.folder_names
            && indices.len() >= 512
            && indices.len() >= self.entries.len() / 2)
            .then(|| self.entries.iter().map(Entry::name).collect::<Vec<_>>());
        indices.sort_unstable_by(|&a, &b| {
            #[cfg(target_os = "macos")]
            if let Some(names) = &names {
                let order = sort
                    .extra
                    .folders
                    .compare(&self.entries[a], &self.entries[b]);
                if !order.is_eq() {
                    return order;
                }
                let order = sort.extra.names(names[a], names[b]);
                if !order.is_eq() {
                    return if sort.descending {
                        order.reverse()
                    } else {
                        order
                    };
                }
                // 同名或忽略大小写后相等时, 仍按次级列, 原始名称和路径决胜
            }
            compare_fields(
                &self.entries[a],
                &self.entries[b],
                sort,
                || (folder_size(a), folder_size(b)),
                |_| Ordering::Equal,
            )
        });
        if sort.extra.group.is_some() {
            // 分组是稳定的最外层排序, 组内保留已计算的多列顺序
            indices.sort_by_cached_key(|&i| sort.extra.group_rank(&self.entries[i]));
        }
    }
}

pub fn compare_fields(
    a: &Entry,
    b: &Entry,
    sort: Sort,
    sizes: impl Fn() -> (Option<u64>, Option<u64>),
    fields: impl Fn(SortKey) -> Ordering,
) -> Ordering {
    let dir_order = sort.extra.folders.compare(a, b);
    let by_name = || sort.extra.names(a.name(), b.name());
    if sort.extra.folder_names
        && sort.extra.folders != FolderOrder::Mixed
        && a.kind == Kind::Directory
        && b.kind == Kind::Directory
    {
        return by_name().then_with(|| a.path.cmp(&b.path));
    }
    let by = |key: SortKey, descending| {
        let direction = |order: Ordering| {
            if descending { order.reverse() } else { order }
        };
        let optional_time = |a, b| optional(a, b, direction, sort.extra.empty_first);
        if key.derived() {
            return direction(fields(key));
        }
        match key {
            SortKey::Dimensions | SortKey::Duration | SortKey::LinkTarget | SortKey::Tags => {
                Ordering::Equal
            }
            SortKey::Name => direction(by_name()),
            SortKey::Size | SortKey::Bytes | SortKey::Kib | SortKey::SizeBar => {
                let (left, right) = sizes();
                optional(
                    a.size.or(left),
                    b.size.or(right),
                    direction,
                    sort.extra.empty_first,
                )
            }
            SortKey::Modified | SortKey::ModifiedBar | SortKey::ModifiedAge => {
                optional_time(a.modified, b.modified)
            }
            SortKey::Created | SortKey::CreatedBar => {
                optional_time(a.details.created, b.details.created)
            }
            SortKey::Accessed => optional_time(a.details.accessed, b.details.accessed),
            SortKey::Attributes => optional(
                a.details.attributes(),
                b.details.attributes(),
                direction,
                sort.extra.empty_first,
            ),
            SortKey::Parent | SortKey::ParentName | SortKey::Grandparent => {
                direction(a.path.parent().cmp(&b.path.parent()))
            }
            SortKey::FullPath | SortKey::RelativePath => {
                direction(sort.extra.names(a.path.as_os_str(), b.path.as_os_str()))
            }
            SortKey::PathLength => direction(
                a.path
                    .to_string_lossy()
                    .chars()
                    .count()
                    .cmp(&b.path.to_string_lossy().chars().count()),
            ),
            SortKey::Stem => direction(a.path.file_stem().cmp(&b.path.file_stem())),
            SortKey::ExtAll => direction(a.path.extension().cmp(&b.path.extension())),
            SortKey::Extension => direction(match (a.extension(), b.extension()) {
                (Some(a), Some(b)) => compare_names_naturally(a, b),
                (a, b) => a.is_some().cmp(&b.is_some()),
            }),
            SortKey::Kind => direction(
                a.kind
                    .cmp(&b.kind)
                    .then_with(|| a.symlink.cmp(&b.symlink))
                    .then_with(|| match (a.extension(), b.extension()) {
                        (Some(a), Some(b)) => compare_names_naturally(a, b),
                        (a, b) => a.is_some().cmp(&b.is_some()),
                    }),
            ),
            _ => Ordering::Equal,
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
        .then_with(|| a.name().cmp(b.name()))
        .then_with(|| a.path.cmp(&b.path))
}

fn optional<T: Ord>(
    a: Option<T>,
    b: Option<T>,
    direction: impl Fn(Ordering) -> Ordering,
    empty_first: bool,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => direction(a.cmp(&b)),
        (a, b) => {
            if empty_first {
                a.is_some().cmp(&b.is_some())
            } else {
                b.is_some().cmp(&a.is_some())
            }
        }
    }
}

pub fn compare_names_naturally(a: &OsStr, b: &OsStr) -> Ordering {
    compare_bytes(a.as_encoded_bytes(), b.as_encoded_bytes(), false, false)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderOrder {
    #[default]
    First,
    Last,
    Mixed,
}
impl FolderOrder {
    pub fn compare(self, a: &Entry, b: &Entry) -> Ordering {
        let d = (b.kind == Kind::Directory).cmp(&(a.kind == Kind::Directory));
        match self {
            Self::First => d,
            Self::Last => d.reverse(),
            Self::Mixed => Ordering::Equal,
        }
    }
}
impl SortOptions {
    pub fn names(self, a: &OsStr, b: &OsStr) -> Ordering {
        let cmp = |a: &OsStr, b: &OsStr| {
            let mut x = a.as_encoded_bytes();
            let mut y = b.as_encoded_bytes();
            if self.trim {
                x = x.trim_ascii();
                y = y.trim_ascii();
            }
            compare_bytes(x, y, self.lexical, self.case_sensitive)
        };
        if self.split_extension {
            let a = std::path::Path::new(a);
            let b = std::path::Path::new(b);
            return cmp(
                a.file_stem().unwrap_or_default(),
                b.file_stem().unwrap_or_default(),
            )
            .then_with(|| {
                cmp(
                    a.extension().unwrap_or_default(),
                    b.extension().unwrap_or_default(),
                )
            });
        }
        cmp(a, b)
    }
}
fn compare_bytes(mut a: &[u8], mut b: &[u8], lexical: bool, case_sensitive: bool) -> Ordering {
    // ASCII 数字按有效位比较,无须把原生文件名转成 UTF-8 或解析成有限宽度整数.

    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        let order = if !lexical && x.is_ascii_digit() && y.is_ascii_digit() {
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
            if case_sensitive {
                x.cmp(&y)
            } else {
                x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase())
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(target_os = "macos")]
#[test]
fn borrowed_names_keep_multi_column_and_alias_order() {
    let entries = (0..1100)
        .map(|i| Entry {
            path: format!("dir-{i}/item{}.txt", i * 67 % 137).into(),
            label: if i % 17 == 0 {
                crate::EntryLabel::custom("ITEM1.txt".into(), Some("txt".into()))
            } else {
                Default::default()
            },
            details: Default::default(),
            kind: if i % 11 == 0 {
                Kind::Directory
            } else {
                Kind::File
            },
            size: Some(i % 13),
            modified: None,
            symlink: false,
            hidden: false,
        })
        .collect();
    let directory = Directory {
        entries,
        skipped: 0,
    };
    for folders in [FolderOrder::First, FolderOrder::Last, FolderOrder::Mixed] {
        for descending in [true, false] {
            let sort = Sort {
                descending,
                extra: SortOptions {
                    folders,
                    then: [Some((SortKey::Size, true)), None],
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut order: Vec<_> = (0..1100).filter(|i| i % 4 != 0).collect();
            let mut expected = order.clone();
            expected.sort_unstable_by(|&a: &usize, &b: &usize| {
                compare_fields(
                    &directory.entries[a],
                    &directory.entries[b],
                    sort,
                    || (None, None),
                    |_| Ordering::Equal,
                )
            });
            directory.sort_indices(&mut order, sort, |_| None);
            assert_eq!(order, expected);
        }
    }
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
