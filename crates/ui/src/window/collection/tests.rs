use super::*;

#[test]
fn station_zoom_preserves_the_top_item_across_column_changes() {
    let old = pictures::Layout::new(900., false, true, Some(136)).grid;
    let new = pictures::Layout::new(900., false, true, Some(160)).grid;
    assert_eq!((old.cols, new.cols), (5, 4));
    let mut wheel = crate::display::ZoomWheel::default();
    let y = old.height * 3.5;
    let zoomed = wheel.reflow(old, new, y, px(400.), 50, None);
    assert_eq!(zoomed, new.height * 3.5);
    assert_eq!(wheel.reflow(new, old, zoomed, px(400.), 50, None), y);
}

#[test]
fn station_grid_keeps_pasted_text_and_images_distinct() {
    let mut c = Collection::default();
    c.add_clip(b"abc".to_vec(), "txt", Some("abc".into()));
    c.add_clip(vec![1, 2, 3], "png", None);
    c.add_clip(vec![4, 5, 6], "png", None);
    let (text, _) = c.items[0].preview().unwrap();
    assert!(!xfm_preview::is_image(&text));
    let (file, source) = c.items[1].preview().unwrap();
    assert!(xfm_preview::is_image(&file));
    assert!(
        matches!(source, xfm_preview::StationSource::Clipboard(bytes) if bytes.as_ref() == [1, 2, 3])
    );
    c.select_marquee([0, 2], false);
    c.remove_selected();
    assert_eq!(c.items.len(), 1);
    assert_eq!(c.items[0].path, file.path);
}

#[test]
fn station_grid_reflows_without_changing_selected_paths_or_shift_anchor() {
    use pictures::Layout;
    let paths = ["a", "b", "c", "d", "e", "f"].map(|s| std::env::temp_dir().join(s));
    let mut c = Collection::default();
    c.add(paths.to_vec());
    let grid = Layout::new(500., false, true, Some(136)).grid;
    assert_eq!(grid.cols, 3);
    c.select(grid.index(px(185.), px(45.)), false, false);
    c.select(grid.index(px(185.), grid.height + px(6.)), true, false);
    assert_eq!(c.selected.len(), 2);
    assert!(c.selected.contains(&paths[1]) && c.selected.contains(&paths[4]));
    let details = Layout::new(500., false, true, None).grid;
    assert_eq!(details.cols, 1);
    c.select(details.index(px(185.), details.height * 2.5), false, true);
    assert_eq!(c.selected.len(), 3);
    assert!(paths[2..=4].iter().all(|p| c.selected.contains(p)));
    assert_eq!(Layout::new(20., false, true, Some(192)).grid.cols, 1);
    assert_eq!(Layout::new(500., false, true, Some(192)).grid.cols, 2);
    assert_eq!(Layout::new(240., true, false, None).grid.height, theme::ROW);
}

#[test]
fn station_marquee_clamps_and_combines_ranges_and_clears_on_blank() {
    let paths = ["a", "b", "c", "d"].map(|s| std::env::temp_dir().join(s));
    let mut c = Collection::default();
    c.add(paths.to_vec());
    c.select(0, false, false);
    c.select_marquee(2..20, false);
    assert_eq!(c.selected.len(), 2);
    assert!(c.selected.contains(&paths[3]));
    assert_eq!(c.anchor, Some(2));
    c.select_marquee(1..3, true);
    assert_eq!(c.selected.len(), 3);
    assert!(!c.selected.contains(&paths[0]));
    c.select_marquee(20..21, true);
    assert_eq!(c.selected.len(), 3);
    c.select(2, false, true);
    assert_eq!(c.selected.len(), 2);
    c.select(10, false, false);
    assert!(c.selected.is_empty() && c.selection_summary.is_empty());
    assert_eq!(c.anchor, None);
}

#[test]
fn station_context_preserves_selection_and_removes_references_only() {
    let root = std::env::temp_dir();
    let paths = ["a.txt", "b.txt", "folder"].map(|p| root.join(p));
    let mut c = Collection::default();
    c.add(paths.to_vec());
    for (idx, item) in c.items.iter_mut().enumerate() {
        item.inspect(
            Some(stamp(
                idx as u64,
                if idx == 2 {
                    ObjectKind::Directory
                } else {
                    ObjectKind::File
                },
            )),
            None,
        );
    }
    c.select(0, false, false);
    c.select(1, true, false);
    assert!(c.selection_summary.contains("34 B"));
    assert!(c.select_context(&paths[0]));
    assert_eq!(c.selected.len(), 2);
    assert_eq!(c.selected_preview().unwrap().0.path, paths[0]);
    c.select(2, true, false);
    assert!(c.selection_summary.contains("1 项未知"));
    assert!(c.select_context(&paths[2]));
    assert!(!c.select_context(&root.join("gone")));
    c.select(2, true, false);
    c.remove_selected();
    assert_eq!(c.items.len(), 1);
    assert_eq!(c.items[0].path, paths[2]);
    assert!(c.selection_summary.is_empty());
}

#[test]
fn station_preview_steps_in_station_order_and_skips_unavailable_sources() {
    let root = std::env::temp_dir();
    let paths = ["a.txt", "b.txt", "c.txt"].map(|p| root.join(p));
    let mut c = Collection::default();
    c.add(paths.to_vec());
    c.items[0].inspect(Some(stamp(0, ObjectKind::File)), None);
    c.items[1].inspect(None, None);
    c.items[2].inspect(Some(stamp(2, ObjectKind::File)), None);
    c.select(0, false, false);
    assert_eq!(c.step_preview(&paths[0], true).unwrap().0.path, paths[2]);
    assert!(c.step_preview(&paths[2], true).is_none());
    assert_eq!(c.step_preview(&paths[2], false).unwrap().0.path, paths[0]);
    assert!(c.select_context(&paths[1]));
    assert_eq!(c.selected.len(), 1);
    assert!(c.selected_preview().is_none());
}

#[test]
fn selection_supports_range_and_toggle_but_only_plans_dragged_files() {
    let base = std::env::temp_dir();
    let mut c = Collection::default();
    c.add(["a", "b", "c"].map(|s| base.join(s)).to_vec());
    for (i, item) in c.items.iter_mut().enumerate() {
        item.inspect(Some(stamp(i as u64, ObjectKind::File)), None);
    }
    c.select(0, false, false);
    c.select(2, false, true);
    assert_eq!(c.selected.len(), 3);
    c.select(1, true, false);
    assert_eq!(
        c.plan(&c.selected.clone()).0,
        [base.join("a"), base.join("c")]
    );
    c.select(1, false, false);
    assert_eq!(c.plan(&c.selected.clone()).0, [base.join("b")]);
}

fn stamp(id: u64, kind: ObjectKind) -> FileStamp {
    FileStamp {
        id: FileId(1, id),
        kind,
        bytes: 17,
        modified: None,
        changed: 0,
        attributes: 0,
    }
}

#[test]
fn deduplicates_only_whole_paths_and_flags_name_collisions() {
    let base = std::env::temp_dir();
    let mut c = Collection::default();
    let a = base.join("甲/config.json");
    let b = base.join("乙/Config.json");
    assert_eq!(
        c.add(vec![a.clone(), b.clone(), a.clone(), "relative.txt".into()]),
        2
    );
    assert_eq!(c.add(vec![a, b]), 0);
    c.summarize(false);
    assert!(c.items.iter().all(|i| i.duplicate));
    c.summarize(true);
    assert!(c.items.iter().all(|i| !i.duplicate));
}

#[test]
fn selection_rechecks_unavailable_replaced_and_nested_paths() {
    let base = std::env::temp_dir();
    let mut c = Collection::default();
    let dir = base.join("a");
    c.add(vec![
        dir.clone(),
        dir.join("child"),
        base.join("b"),
        base.join("c"),
    ]);
    let folder = stamp(0, ObjectKind::Directory);
    let file = stamp(1, ObjectKind::File);
    c.items[0].inspect(Some(folder), Some(&dir.join("new")));
    assert_eq!(c.items[0].state, State::Same);
    c.items[0].inspect(Some(folder), None);
    c.items[1].inspect(Some(file), None);
    c.items[2].inspect(None, None);
    c.items[3].inspect(Some(file), None);
    c.items[3].inspect(Some(stamp(2, ObjectKind::File)), None);
    assert_eq!(
        c.plan(&c.items.iter().map(|i| i.path.clone()).collect()).0,
        vec![dir]
    );
    assert_eq!(c.items[1].state, State::Nested);
    assert_eq!(c.items[2].state, State::Missing);
    assert_eq!(c.items[3].state, State::Changed);
}

#[test]
fn station_reports_only_the_current_selection_and_preserves_progress_on_retry() {
    let mut c = Collection::default();
    let paths: Vec<_> = (0..10)
        .map(|n| std::env::temp_dir().join(n.to_string()))
        .collect();
    c.add(paths.clone());
    c.items[9].state = State::Done;
    c.batch.files = 3;
    c.finish(&paths[..3], 3, &[], false);
    assert_eq!(c.note, "本次已复制 3 项");
    assert_eq!(c.done, 4);
    c.batch = CopySummary {
        files: 4,
        clips: 2,
        ..Default::default()
    };
    c.finish(&paths[3..6], 2, &[1], true);
    assert_eq!(
        c.note,
        "已保存 2 项剪贴板内容, 已复制 1 项文件, 1 项有跳过, 2 项文件未复制"
    );
    c.finish(&paths[5..6], 1, &[], false);
    assert_eq!(
        c.note,
        "已保存 2 项剪贴板内容, 已复制 2 项文件, 1 项有跳过, 1 项文件未复制"
    );
}

#[test]
fn station_preflight_and_queue_cancellation_report_saved_clips() {
    let mut c = Collection::default();
    c.batch.files = 3;
    c.batch.clips = 2;
    c.copy_stopped("请检查来源和目标");
    assert_eq!(
        c.note,
        "已保存 2 项剪贴板内容, 3 项文件未复制 | 请检查来源和目标"
    );
    c.copy_stopped("已取消排队");
    assert_eq!(c.note, "已保存 2 项剪贴板内容, 3 项文件未复制 | 已取消排队");
}

#[test]
fn retries_exclude_successes_even_after_partial_cancellation() {
    let base = std::env::temp_dir();
    let paths = ["a", "b", "c", "d"].map(|p| base.join(p));
    let mut c = Collection::default();
    c.add(paths.to_vec());
    for (idx, i) in c.items.iter_mut().enumerate() {
        i.inspect(Some(stamp(idx as u64, ObjectKind::File)), None);
    }
    c.batch.files = paths.len();
    c.finish(&paths, 3, &[2, 1], false);
    assert_eq!(c.note, "本次已复制 1 项, 2 项有跳过, 1 项文件未复制");
    assert_eq!(c.done, 1);
    assert_eq!(c.items[1].state, State::Skipped);
    assert_eq!(c.items[2].state, State::Skipped);
    assert_eq!(c.items[3].state, State::Ready);
    c.finish(&paths[3..], 0, &[], true);
    assert_eq!(c.items[3].state, State::Failed);
    for i in c.items.iter_mut().filter(|i| i.state != State::Done) {
        i.inspect(i.stamp, Some(&base.join("out")));
    }
    assert_eq!(
        c.plan(&c.items.iter().map(|i| i.path.clone()).collect()).0,
        paths[1..]
    );
}
