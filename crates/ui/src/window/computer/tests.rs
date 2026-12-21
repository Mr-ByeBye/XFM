use super::*;
use xfm_core::{COMPUTER, DirectoryView, ViewOptions};

#[test]
fn computer_mode_round_trips_without_enabling_arbitrary_relative_views() {
    let mut view = ViewOptions::default();
    assert_eq!(computer_mode(&view), Display::Details);
    let setting = |path: &str, mode: u8| DirectoryView {
        photo_group: 0,
        path: path.into(),
        mode,
        icon_size: 0,
        key: SortKey::Name,
        descending: false,
        extra: Default::default(),
        columns: vec![],
    };
    view.save_directory_view(setting("此电脑", 2));
    view.save_directory_view(setting("relative", 2));
    assert!(view.directory_views.is_empty());
    view.save_directory_view(setting(r"C:\", 1));
    for mode in Display::MODES {
        view.save_directory_view(setting(COMPUTER, mode.saved().unwrap().0));
        assert_eq!(computer_mode(&view), mode);
        assert_eq!(view.directory_views.len(), 2);
        assert_eq!(view.directory_view(Path::new(r"C:\")).unwrap().mode, 1);
    }
    let mut zoom = setting(COMPUTER, 7);
    zoom.icon_size = 32;
    view.save_directory_view(zoom);
    assert_eq!(computer_mode(&view), Display::Medium.at_size(32));
    view.save_directory_view(setting(COMPUTER, 255));
    assert_eq!(computer_mode(&view), Display::Details);
}

fn drives() -> Drives {
    let mut drives = Drives::default();
    for (letter, kind) in [
        ('C', Some(DriveKind::Fixed)),
        ('D', Some(DriveKind::Fixed)),
        ('E', Some(DriveKind::Fixed)),
        ('Y', Some(DriveKind::Network)),
        ('Z', Some(DriveKind::Network)),
        ('X', None),
    ] {
        let info = kind.map(|kind| DriveInfo {
            unlock: Default::default(),
            usb: None,
            kind,
            label: String::new(),
            file_system: String::new(),
            space: None,
        });
        drives.rows.push((format!("{letter}:\\").into(), info));
    }
    drives
}

#[test]
fn reusing_drive_letter_never_installs_the_previous_devices_info() {
    let mut d = drives();
    let path = PathBuf::from(r"E:\");
    d.loading.insert(path.clone());
    let old = d.rows[2].1.take().unwrap();
    assert!(d.accept_info(&path, old, false));
    assert!(!d.loading.contains(&path));
    assert!(d.rows[2].1.is_none());
    d.rows.retain(|(root, _)| root != &path);
    let removed = d.rows[0].1.take().unwrap();
    assert!(!d.accept_info(&path, removed, false));
    assert!(!d.rows.iter().any(|(root, _)| root == &path));
}

#[test]
fn every_view_groups_drives_once_and_tracks_header_offsets() {
    let drives = drives();
    for mode in Display::MODES
        .into_iter()
        .flat_map(|v| [v, v.at_size(12), v.at_size(88)])
    {
        for width in [theme::MIN_PANE, 463., 640., 980., 1800.] {
            let grid = drive_grid(mode, width);
            if mode.preset() == Display::Thumbnails {
                assert!(grid.height >= px(drive_icon_size(mode) + 60.));
                assert!(grid.cell >= px(164.));
            }
            let layout = drives.layout(grid.cols);
            let mut headings = Vec::new();
            let mut next = 0;
            for (i, row) in layout.iter().enumerate() {
                if let Some(count) = row.heading_count {
                    headings.push(count);
                }
                assert_eq!(row.child, i + headings.len());
                assert_eq!(row.disks.start, next);
                assert!((1..=grid.cols).contains(&row.disks.len()));
                let category_at = |j: usize| category(drives.rows[j].1.as_ref());
                assert!(
                    row.disks
                        .clone()
                        .all(|j| category_at(j) == category_at(next))
                );
                next = row.disks.end;
            }
            assert_eq!(headings, [3, 2, 1]);
            assert_eq!(next, drives.rows.len());
        }
    }
}

#[test]
fn movement_handles_partial_rows_groups_and_empty_views() {
    use DriveMotion::*;
    use RowMotion::*;
    let layout = drives().layout(2);
    let step = |current, motion| target(&layout, current, motion, 2);
    assert_eq!(step(None, Vertical(Up)), Some(5));
    assert_eq!(step(None, Vertical(Down)), Some(0));
    assert_eq!(step(Some(1), Vertical(Down)), Some(2));
    assert_eq!(step(Some(2), Next), Some(3));
    assert_eq!(step(Some(3), Previous), Some(2));
    assert_eq!(step(Some(1), Vertical(PageDown)), Some(4));
    assert_eq!(step(Some(4), Vertical(PageUp)), Some(1));
    assert_eq!(step(Some(4), Vertical(Last)), Some(5));
    assert_eq!(step(Some(5), Vertical(First)), Some(0));
    assert_eq!(target(&[], None, Next, 1), None);
}

#[test]
fn drive_selection_is_root_based_during_async_regrouping() {
    let mut tab = DirectoryTab::new(1, COMPUTER.into());
    let mut drives = drives();
    tab.selected_drive = Some(r"Z:\".into());
    assert_eq!(drives.selection(&tab), Some(4));
    drives.rows.swap(3, 4);
    assert_eq!(drives.selection(&tab), Some(3));
    drives.rows.remove(3);
    assert_eq!(drives.selection(&tab), None);
    assert!(tab.selection.is_empty());
}

#[test]
fn keyboard_navigation_reaches_devices_without_manufacturing_paths() {
    let d = drives();
    let n = d.rows.len();
    let rows = d.with_devices(3, 2);
    assert_eq!(rows[rows.len() - 2].disks, n..n + 1);
    assert_eq!(rows.last().unwrap().disks, n + 1..n + 2);
    assert_eq!(target(&rows, Some(n - 1), DriveMotion::Next, 1), Some(n));
    assert_eq!(
        target(&rows, Some(n), DriveMotion::Vertical(RowMotion::Down), 1),
        Some(n + 1)
    );
    assert_eq!(
        target(&rows, Some(n), DriveMotion::Previous, 1),
        Some(n - 1)
    );
    assert_eq!(Drives::default().with_devices(1, 1)[0].child, 1);
}
