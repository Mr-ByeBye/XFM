//! 只写入用户明确更改的属性位, 由各平台基于原生句柄核验对象及回读结果.
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
#[cfg(windows)]
#[path = "attributes/windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "attributes/macos.rs"]
mod native;
use super::check;
pub use native::*;
use native::{EDITABLE, Item};

pub struct Selection {
    items: Vec<Item>,
    all: u32,
    any: u32,
    pub allocated: Option<u64>,
    #[cfg(target_os = "macos")]
    pub dot_hidden: bool,
    #[cfg(windows)]
    pub downloaded: bool,
}

impl Selection {
    pub fn state(&self, bit: u32) -> Option<bool> {
        ((self.all ^ self.any) & bit == 0).then_some(self.all & bit != 0)
    }
    pub fn first(&self) -> u32 {
        self.items[0].bits
    }
}

#[derive(Default, Clone, Copy)]
pub struct Edit {
    pub mask: u32,
    pub value: u32,
    pub recursive: bool,
}
#[derive(Default)]
pub struct Report {
    pub changed: usize,
    pub failed: usize,
    pub first_error: Option<String>,
    pub cancelled: bool,
}

impl Report {
    fn fail(&mut self, path: &Path, e: io::Error) {
        self.failed += 1;
        self.first_error
            .get_or_insert_with(|| format!("{} - {e}", path.display()));
    }
}

struct Job<'a> {
    edit: Edit,
    report: Report,
    stop: &'a AtomicBool,
}

impl Job<'_> {
    fn stopped(&mut self) -> bool {
        self.report.cancelled |= self.stop.load(Ordering::Relaxed);
        self.report.cancelled
    }
}
pub fn apply(paths: &[PathBuf], original: &Selection, edit: Edit, stop: &AtomicBool) -> Report {
    let mut job = Job {
        edit,
        report: Report::default(),
        stop,
    };
    if paths.len() != original.items.len() || edit.mask == 0 || edit.mask & !EDITABLE != 0 {
        job.report
            .fail(Path::new(""), io::ErrorKind::InvalidInput.into());
    } else {
        for (path, &old) in paths.iter().zip(&original.items) {
            if job.stopped() {
                break;
            }
            job.visit(path, Some(old), 0);
        }
    }
    job.report
}
