use std::path::Path;

use xfm_core::{Selection, SelectionMode};

#[test]
fn single_item_details_follow_selection_even_if_the_cursor_was_toggled_off() {
    let [first, second] = ["first.txt", "second.txt"].map(Path::new);
    let mut selection = Selection::default();
    selection.select([first, second], 0, SelectionMode::Replace);
    selection.select([first, second], 1, SelectionMode::Toggle);
    assert_eq!(selection.single_path(), None);
    selection.select([first, second], 1, SelectionMode::Toggle);
    assert_eq!(selection.cursor(), Some(second));
    assert_eq!(selection.single_path(), Some(first));
    selection.clear();
    assert_eq!(selection.single_path(), None);
}

#[test]
fn toggle_and_range_use_path_identity_after_reordering() {
    let [a, b, c] = ["a.txt", "b.txt", "c.txt"].map(Path::new);
    let mut selection = Selection::default();
    selection.select([a, b, c], 0, SelectionMode::Replace);
    selection.select([a, b, c], 1, SelectionMode::Toggle);
    assert!(selection.contains(a) && selection.contains(b));
    selection.select([c, b, a], 0, SelectionMode::Extend);
    assert!(selection.contains(b) && selection.contains(c));
    assert!(!selection.contains(a));
    assert_eq!(selection.cursor(), Some(c));
}

#[test]
fn filtering_discards_invisible_paths_and_cursor() {
    let [a, b, c] = ["中文.txt", "b.txt", "c.txt"].map(Path::new);
    let mut selection = Selection::default();
    selection.select([a, b, c], 0, SelectionMode::Replace);
    selection.select([a, b, c], 2, SelectionMode::Toggle);
    selection.retain_visible([a, b]);
    assert!(selection.contains(a));
    assert!(!selection.contains(c));
    assert_eq!(selection.cursor(), None);
    selection.select([a, b], 1, SelectionMode::Extend);
    assert_eq!(selection.len(), 1);
    assert!(selection.contains(b));
}
