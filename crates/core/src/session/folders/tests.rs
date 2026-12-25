use super::*;
use crate::{Directory, FolderOrder};
fn file(s: &str) -> Entry {
    let path = PathBuf::from(s);
    Entry {
        details: Default::default(),
        extension: path.extension().map(ToOwned::to_owned),
        path,
        name: s.into(),
        kind: Kind::File,
        symlink: false,
        hidden: false,
        size: Some(0),
        modified: None,
    }
}
#[test]
fn folder_placement_independent_of_direction() {
    let mut d = file("b");
    d.kind = Kind::Directory;
    let dir = Directory {
        entries: vec![file("a"), d, file("c")].into(),
        skipped: 0,
    };
    let mut sort = Sort {
        descending: true,
        ..Default::default()
    };
    for (mode, expected) in [
        (FolderOrder::First, [1, 2, 0]),
        (FolderOrder::Last, [2, 0, 1]),
        (FolderOrder::Mixed, [2, 1, 0]),
    ] {
        sort.extra.folders = mode;
        assert_eq!(dir.ordered(sort), expected);
    }
}
#[test]
fn numeric_order_and_spaces_are_independent() {
    let mut options = crate::SortOptions::default();
    assert!(options.names("a2".as_ref(), "a10".as_ref()).is_lt());
    options.lexical = true;
    assert!(options.names("a2".as_ref(), "a10".as_ref()).is_gt());
    options.trim = true;
    assert!(options.names(" a  ".as_ref(), "A".as_ref()).is_eq());
    options.case_sensitive = true;
    assert!(options.names(" a ".as_ref(), "A".as_ref()).is_gt());
}
#[test]
fn include_and_exclude_prioritize_exclusion() {
    let opts = FolderOptions {
        include: "p?c*.jpg, *.png".into(),
        exclude: "*temp*;草稿".into(),
        ..Default::default()
    };
    assert!(opts.accepts(&file("P图c01.JPG")));
    assert!(!opts.accepts(&file("temp.png")));
    assert!(!opts.accepts(&file("草稿.png")));
    assert!(!opts.accepts(&file("other.md")));
    let mut d = file("music");
    d.kind = Kind::Directory;
    assert!(opts.accepts(&d));
}
#[test]
fn recommendations_are_optional_and_do_not_install() {
    let path = std::env::temp_dir();
    let mut views = FolderViews::default();
    let files = [file("a.mp3"), file("b.flac"), file("c.txt")];
    assert_eq!(views.detect(&path, &files), None);
    views.threshold = 60;
    assert_eq!(views.detect(&path, &files), Some(4));
    assert!(views.rule(&path).is_none());
    views.recommend = false;
    assert_eq!(views.detect(&path, &files), None);
}
#[test]
fn fields_have_unique_keys() {
    let keys = crate::FIELDS
        .iter()
        .map(|f| f.0)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(keys.len(), crate::FIELDS.len());
    for &(k, g, label, _) in crate::FIELDS {
        assert_eq!(k.label_key(), label);
        assert!(crate::COLUMN_GROUPS.contains(&g))
    }
}

#[test]
fn folder_patterns_separate_files_directories_and_legacy_exclusions() {
    let mut d = file("draft");
    d.kind = Kind::Directory;
    let mut opts: FolderOptions =
        serde_json::from_str(r#"{"exclude":"draft"}"#).expect("old options");
    assert!(!opts.accepts(&d));
    opts.exclude_dirs = Some(String::new());
    assert!(opts.accepts(&d));
    assert!(!opts.accepts(&file("draft.md")));
    opts.include_dirs = "art*".into();
    assert!(!opts.accepts(&d));
    opts.include_dirs = r"(?i)^DRA\w{1,3}$".into();
    opts.include = "*.png\nP?c*.jpg".into();
    opts.regex[2] = true;
    let filter = opts.compile_filters().expect("valid expression");
    assert!(filter.accepts(&d));
    assert!(filter.accepts(&file("p图c.JPG")));
    assert!(!filter.accepts(&file("draft.png")));
    assert!(!filter.accepts(&file("other.txt")));
    opts.include_dirs = "[".into();
    assert!(matches!(opts.compile_filters(), Err(2)));
}
#[test]
fn attribute_only_and_combined_filters() {
    let mut opts = FolderOptions::default();
    let mut item = file("x.pdf");
    item.details.attributes = Some(crate::Attributes {
        readonly: true,
        ..Default::default()
    });
    opts.attributes[0] = 1 | 2;
    assert!(opts.accepts(&item));
    assert!(!opts.accepts(&file("x.pdf")));
    opts.attributes[1] = 1;
    opts.exclude = "*.jpg".into();
    assert!(opts.accepts(&item));
    opts.exclude = "*.pdf".into();
    assert!(!opts.accepts(&item));
}
#[test]
fn group_direction_preserves_inner_order_and_folder_bucket() {
    let mut d = file("dir");
    d.kind = Kind::Directory;
    let dir = Directory {
        entries: vec![file("z.txt"), file("b.jpg"), file("a.txt"), d].into(),
        skipped: 0,
    };
    let mut sort = Sort::default();
    sort.extra.group = Some(SortKey::Kind);
    assert_eq!(dir.ordered(sort), [3, 1, 2, 0]);
    sort.extra.group_reverse = true;
    assert_eq!(dir.ordered(sort), [3, 2, 0, 1]);
    sort.extra.group = Some(SortKey::Name);
    sort.extra.group_folders = true;
    assert_eq!(dir.ordered(sort), [3, 0, 1, 2]);
}
#[test]
fn monthly_group_coalesces_days_for_all_date_keys() {
    let mut a = file("a");
    let mut b = file("b");
    for (e, day) in [(&mut a, 6), (&mut b, 10)] {
        let t = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(86400 * day));
        e.modified = t;
        e.details.created = t;
        e.details.accessed = t;
    }
    for key in [SortKey::Created, SortKey::Modified, SortKey::Accessed] {
        let mut o = crate::SortOptions {
            group: Some(key),
            ..Default::default()
        };
        assert_ne!(o.group_rank(&a), o.group_rank(&b));
        o.group_month = true;
        assert_eq!(o.group_rank(&a), o.group_rank(&b));
    }
}
