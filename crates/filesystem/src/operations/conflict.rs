use std::{path::PathBuf, time::SystemTime};

use xfm_platform::{FileStamp, ObjectKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Replace,
    Merge,
    Skip,
    KeepBoth,
    Cancel,
}

#[derive(Clone, Copy)]
pub struct Answer {
    pub decision: Decision,
    pub repeat: bool,
    /// 仅对合并目录内的同名普通文件生效, 不修改任务中独立文件的处理方式
    pub merge_files: Option<Decision>,
}

impl Answer {
    pub const fn once(decision: Decision) -> Self {
        Self {
            decision,
            repeat: false,
            merge_files: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConflictKind {
    Files,
    Directories,
    Different,
}

#[derive(Clone, Debug)]
pub struct ConflictItem {
    pub path: PathBuf,
    pub bytes: Option<u64>,
    pub modified: Option<SystemTime>,
    pub kind: ObjectKind,
}

impl ConflictItem {
    pub(super) fn new(path: PathBuf, stamp: FileStamp) -> Self {
        Self {
            path,
            bytes: (stamp.kind == ObjectKind::File).then_some(stamp.bytes),
            modified: stamp.modified,
            kind: stamp.kind,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Conflict {
    pub kind: ConflictKind,
    pub source: ConflictItem,
    pub target: ConflictItem,
}

impl ConflictKind {
    pub(super) fn between(source: ObjectKind, target: ObjectKind) -> Self {
        match (source, target) {
            (ObjectKind::File, ObjectKind::File) => Self::Files,
            (ObjectKind::Directory, ObjectKind::Directory) => Self::Directories,
            _ => Self::Different,
        }
    }

    pub fn allows(self, decision: Decision) -> bool {
        match decision {
            Decision::Replace => self == Self::Files,
            Decision::Merge => self == Self::Directories,
            _ => true,
        }
    }
}
