#![cfg(feature = "package")]
use std::{
    io::ErrorKind,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use xfmbook::{Epub, chapter::Issue, package::Package};

fn open(case: &str, cancelled: Arc<AtomicBool>) -> std::io::Result<Package> {
    Package::open(
        format!("{}/tests/packages/{case}.epub", env!("CARGO_MANIFEST_DIR")),
        cancelled,
    )
}
#[test]
fn duplicate_and_parent_rejected() {
    for case in ["duplicate", "outside"] {
        assert!(matches!(open(case,Default::default()),Err(e) if e.kind()==ErrorKind::InvalidData));
    }
}
#[test]
fn unicode_lookup_and_cancel() {
    let flag = Arc::new(AtomicBool::new(false));
    let book = Epub::from_source(open("unicode", flag.clone()).unwrap()).unwrap();
    assert!(book.chapter_markup(0).unwrap().contains("<p>second</p>"));
    flag.store(true, Ordering::Relaxed);
    assert_eq!(book.chapter_markup(1).unwrap_err().issue, Issue::Cancelled);
}
#[test]
fn archive_errors_do_not_hide_good_chapters() {
    for (case, issue) in [("crc", Issue::Corrupt), ("limit", Issue::TooLarge)] {
        let book = Epub::from_source(open(case, Default::default()).unwrap()).unwrap();
        let mut seen = Vec::new();
        book.visit_chapters(0, |i, r| {
            seen.push((i, r.err().map(|e| e.issue)));
            true
        });
        assert_eq!(seen, vec![(0, Some(issue)), (1, None)]);
    }
}
