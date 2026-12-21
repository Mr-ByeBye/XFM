use std::{ffi::OsString, path::PathBuf, sync::Arc, time::SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Directory,
    Application,
    File,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Attributes {
    pub readonly: bool,
    pub hidden: bool,
    pub system: bool,
    pub archive: bool,
    pub directory: bool,
    pub link: bool,
    pub compressed: bool,
    pub encrypted: bool,
    pub offline: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntryDetails {
    pub created: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub attributes: Option<Attributes>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub details: EntryDetails,
    pub path: PathBuf,
    pub name: OsString,
    pub extension: Option<OsString>,
    pub kind: Kind,
    pub symlink: bool,
    pub hidden: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

// iWork 也会把文档存成目录包, 列表中的目录不一定有单独的扩展名字段.
pub fn is_iwork_package(entry: &Entry) -> bool {
    entry.kind == Kind::Directory && has_iwork_extension(&entry.path)
}

pub fn has_iwork_extension(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["pages", "numbers", "key"]
            .iter()
            .any(|name| ext.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
    })
}

#[derive(Clone, Debug, Default)]
pub struct Directory {
    pub entries: Arc<[Entry]>,
    pub skipped: usize,
}
