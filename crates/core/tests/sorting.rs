use std::path::PathBuf;

use xfm_core::{Directory, Entry, Kind, Sort, SortKey};

fn file(name: &str, kind: Kind, size: Option<u64>, hidden: bool) -> Entry {
    let path = PathBuf::from(name);
    Entry {
        name: name.into(),
        extension: path.extension().map(ToOwned::to_owned),
        path,
        kind,
        size,
        hidden,
        modified: None,
        details: Default::default(),
        symlink: false,
    }
}

fn names(dir: &Directory, sort: Sort) -> Vec<&str> {
    dir.ordered(sort)
        .into_iter()
        .map(|i| dir.entries[i].name.to_str().unwrap())
        .collect()
}

#[test]
fn detail_columns_sort_metadata_and_keep_missing_times_last() {
    use std::time::{Duration, UNIX_EPOCH};
    let mut older = file("z.log", Kind::File, None, false);
    let mut newer = file("b.txt", Kind::File, None, false);
    older.details.created = Some(UNIX_EPOCH);
    newer.details.created = Some(UNIX_EPOCH + Duration::from_secs(10));
    older.details.accessed = newer.details.created;
    newer.details.accessed = older.details.created;
    older.details.attributes = Some(Default::default());
    newer.details.attributes = Some(xfm_core::Attributes {
        readonly: true,
        ..Default::default()
    });
    newer.path = PathBuf::from("z/b.txt");
    older.path = PathBuf::from("a/z.log");
    let dir = Directory {
        entries: [newer, older, file("a.zip", Kind::File, None, false)].into(),
        skipped: 0,
    };
    let ordered = |key, descending| {
        dir.ordered(Sort {
            key,
            descending,
            ..Default::default()
        })
    };
    for key in [SortKey::Created, SortKey::Attributes] {
        assert_eq!(ordered(key, false), [1, 0, 2]);
        assert_eq!(ordered(key, true), [0, 1, 2]);
    }
    assert_eq!(ordered(SortKey::Extension, false), [1, 0, 2]);
    assert_eq!(ordered(SortKey::Accessed, false), [0, 1, 2]);
    assert_eq!(ordered(SortKey::Parent, false), [2, 1, 0]);
}

#[test]
fn natural_names_handle_large_numbers_and_stable_ties() {
    let dir = Directory {
        entries: [
            file("file10.txt", Kind::File, None, false),
            file("file02.txt", Kind::File, None, false),
            file("file1000000000000000000000000.txt", Kind::File, None, false),
            file("file2.txt", Kind::File, None, false),
            file("File2.txt", Kind::File, None, false),
        ]
        .into(),
        skipped: 0,
    };
    assert_eq!(
        names(&dir, Sort::default()),
        [
            "File2.txt",
            "file2.txt",
            "file02.txt",
            "file10.txt",
            "file1000000000000000000000000.txt"
        ]
    );
}

#[test]
fn folders_precede_files_in_both_directions_and_unknown_size_is_last() {
    let dir = Directory {
        entries: [
            file("small", Kind::File, Some(1), false),
            file("other", Kind::File, None, false),
            file("Z folder", Kind::Directory, None, false),
            file("big", Kind::File, Some(5), false),
        ]
        .into(),
        skipped: 0,
    };
    let mut sort = Sort {
        key: SortKey::Size,
        ..Sort::default()
    };
    assert_eq!(names(&dir, sort), ["Z folder", "small", "big", "other"]);
    sort.descending = true;
    assert_eq!(names(&dir, sort), ["Z folder", "big", "small", "other"]);
}

#[test]
fn hidden_items_are_filtered_before_ordering() {
    let dir = Directory {
        entries: [
            file(".hidden", Kind::Directory, None, true),
            file("visible", Kind::File, None, false),
        ]
        .into(),
        skipped: 0,
    };
    assert_eq!(names(&dir, Sort::default()), ["visible"]);
    assert_eq!(
        names(
            &dir,
            Sort {
                show_hidden: true,
                ..Sort::default()
            }
        ),
        [".hidden", "visible"]
    );
}
