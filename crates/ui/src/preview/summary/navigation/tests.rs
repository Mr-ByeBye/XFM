use super::*;

fn row(path: &str, depth: usize, folder: bool) -> Row {
    let path = PathBuf::from(path);
    let item = Entry {
        kind: if folder { Kind::Directory } else { Kind::File },
        label: Default::default(),
        path,
        size: None,
        modified: None,
        hidden: false,
        symlink: false,
        details: Default::default(),
    };
    Row {
        depth,
        item: Item::Entry(
            Arc::new(item),
            folder.then_some(FileId(1, depth as u64 + 1)),
        ),
    }
}
fn sample() -> Tree {
    Tree {
        rows: vec![
            row("root/a", 0, true),
            row("root/a/b", 1, true),
            row("root/a/b/f.txt", 2, false),
            row("root/a/t.jpg", 1, false),
            row("root/name.png", 0, false),
            row("root/report.xlsx", 0, false),
        ],
        nav: Some(Box::default()),
        ..Default::default()
    }
}
#[test]
fn nested_scope_restores_scroll_selection_and_descendants() {
    let mut t = sample();
    let before = t.scroll().unwrap();
    t.enter(Path::new("root"), Path::new("root/a/b"));
    assert_eq!(t.visible(), 2..3);
    t.ascend(false);
    assert_eq!(t.visible(), 1..4);
    assert!(t.selected(t.rows[1].entry().unwrap()));
    t.ascend(false);
    assert_eq!(t.visible(), 0..6);
    assert!(std::rc::Rc::ptr_eq(&t.scroll().unwrap().0, &before.0));
    assert!(t.expanded(0) && t.expanded(1));
}
#[test]
fn navigation_stays_in_one_folder_and_skips_links() {
    let mut t = sample();
    let name = Path::new("root/name.png");
    assert!(t.adjacent(name, -1).is_none());
    assert_eq!(t.adjacent(name, 1).unwrap().name(), "report.xlsx");
    assert!(t.adjacent(Path::new("root/a/t.jpg"), 1).is_none());
    if let Item::Entry(item, _) = &mut t.rows[5].item {
        Arc::make_mut(item).symlink = true;
    }
    assert!(t.adjacent(name, 1).is_none());
}
#[test]
fn root_escape_and_validation_ignore_unrelated_branches() {
    let mut t = sample();
    let root = Path::new("root");
    t.enter(root, Path::new("root/a/b"));
    t.ascend(true);
    assert_eq!(t.level(), 0);
    assert!(t.selected(t.rows[0].entry().unwrap()));
    assert_eq!(t.ancestors(root, FileId(1, 0), 3).len(), 2);
    assert_eq!(
        t.ancestors(root, FileId(1, 0), 5),
        vec![(root.to_owned(), FileId(1, 0))]
    );
}
#[test]
fn mixed_folder_prefers_list_and_image_album_keeps_grid() {
    let mut t = sample();
    assert!(t.mixed());
    t.rows = vec![row("root/a.png", 0, false), row("root/b.jpg", 0, false)];
    assert!(!t.mixed());
}
