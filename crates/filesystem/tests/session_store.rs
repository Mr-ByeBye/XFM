use std::{fs, path::PathBuf};

use tempfile::tempdir;
use xfm_core::{
    FavoriteList, PaneState, RenamePolicy, Session, Sort, TabState, ThemeChoice, WindowState,
};
use xfm_filesystem::SessionStore;

#[test]
fn each_backup_group_survives_reopening_without_touching_other_groups() {
    use xfm_core::{DetailColumn, SortKey, TabGroup, rename};
    use xfm_filesystem::snapshots::{self, Kind};
    let tmp = tempdir().unwrap();
    let root = tmp.path().to_owned();
    let current = Session::default();
    let mut source = current.clone();
    source.desktop.language = "ja-JP".into();
    source.desktop.view.hide_column_button = !current.desktop.view.hide_column_button;
    source.sidebar_visible = !current.sidebar_visible;
    source.desktop.view.detail_columns[0] = vec![DetailColumn {
        key: SortKey::Name,
        width: Some(145),
    }];
    source.home_directory = Some(root.clone());
    let tabs = vec![TabState {
        path: root.clone(),
        ..Default::default()
    }];
    source.tab_groups.push(TabGroup {
        position: xfm_core::GroupPosition::End,
        tabs: tabs.clone(),
        color: Default::default(),
        name: "group".into(),
        current: 0,
    });
    source.panes[0].tabs = tabs;
    source.desktop.quick_tools.tags.push(("tag".into(), 1));
    source.rename_presets.push(rename::Preset {
        title: "preset".into(),
        rule: Default::default(),
    });
    source.desktop.network_locations.push(root.join("location"));
    source.desktop.quick_tools.recent.push("recent".into());
    let import =
        snapshots::inspect(&snapshots::export(&source, &root, Kind::Manual).unwrap()).unwrap();
    for bit in 0..snapshots::LABELS.len() {
        let dir = root.join(bit.to_string());
        fs::create_dir(&dir).unwrap();
        let next = import.apply(&current, 1 << bit).unwrap();
        let (store, _) = SessionStore::open(&dir).unwrap();
        store.save(&next).unwrap();
        drop(store);
        let (_store, after) = SessionStore::open(&dir).unwrap();
        let s = after.session;
        let different = [
            s.desktop.language != current.desktop.language,
            s.desktop.view.hide_column_button != current.desktop.view.hide_column_button,
            s.sidebar_visible != current.sidebar_visible,
            s.desktop.view.detail_columns != current.desktop.view.detail_columns,
            s.home_directory != current.home_directory,
            s.tab_groups != current.tab_groups,
            s.panes != current.panes,
            s.desktop.quick_tools.tags != current.desktop.quick_tools.tags,
            !s.rename_presets.is_empty(),
            s.desktop.network_locations != current.desktop.network_locations,
            s.desktop.quick_tools.recent != current.desktop.quick_tools.recent,
        ];
        for (i, changed) in different.iter().enumerate() {
            assert_eq!(*changed, bit == i, "selected group {bit}, field {i}");
        }
    }
}

#[cfg(windows)]
#[test]
fn search_scope_and_hint_survive_a_profile_restart() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("session.json"),
        r#"{"version":1,"local_search_hint_seen":true,"windows_preferences":{"search":{"excluded_drives":["x","X","?","F:","z"]}}}"#
    ).unwrap();
    let (store, mut load) = SessionStore::open(dir.path()).unwrap();
    assert!(load.session.local_search_hint_seen);
    assert!(!load.session.search_storage_hint_seen);
    assert_eq!(
        load.session.desktop.search.excluded_drives,
        ['X', 'Z'].into()
    );
    load.session.search_storage_hint_seen = true;
    load.session.desktop.search.index_parent = Some(dir.path().join("搜索 索引"));
    store.save(&load.session).unwrap();
    drop(store);
    let (_, restored) = SessionStore::open(dir.path()).unwrap();
    assert!(restored.session.search_storage_hint_seen);
    assert_eq!(restored.session.desktop.search, load.session.desktop.search);
}

#[test]
fn legacy_toolbar_keeps_size_and_first_local_search_notice_is_remembered() {
    let root = tempdir().unwrap();
    let file = root.path().join("session.json");
    for (large, expected) in [(false, 16), (true, 20)] {
        let old = serde_json::json!({"version": 1, "toolbar": {"large_icons": large}});
        fs::write(&file, old.to_string()).unwrap();
        let (store, mut load) = SessionStore::open(root.path()).unwrap();
        assert_eq!(load.session.toolbar.icon_size(), expected);
        assert!(!load.session.local_search_hint_seen);
        load.session.local_search_hint_seen = true;
        for size in xfm_core::ToolbarSettings::ICON_SIZES {
            load.session.toolbar.set_icon_size(size);
            store.save(&load.session).unwrap();
            let saved: Session = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert!(saved.local_search_hint_seen);
            assert_eq!(saved.toolbar.icon_size(), size);
            assert_eq!(saved.toolbar.large_icons, size > 16);
        }
        drop(store);
        let (_, reopened) = SessionStore::open(root.path()).unwrap();
        assert!(reopened.session.local_search_hint_seen);
        assert_eq!(reopened.session.toolbar.icon_size(), 32);
    }
}

#[test]
fn exported_backups_are_standalone_and_never_overwrite() {
    let root = tempdir().unwrap();
    let dest = root.path().join("备份 目录");
    let (store, mut state) = SessionStore::open(root.path()).unwrap();
    let session = &mut state.session;
    session.desktop.backup.directory = Some(dest.clone());
    session.desktop.backup.enabled = true;
    store.save(session).unwrap();
    let export = |s: &Session| SessionStore::export_snapshot(s, "20261216-102030");
    assert!(export(session).is_err());
    assert!(!dest.exists());
    fs::create_dir(&dest).unwrap();
    let collision = dest.join("XFM-session-20261216-102030.json");
    fs::write(&collision, "keep").unwrap();
    let a = export(session).unwrap();
    let b = export(session).unwrap();
    assert_ne!(a, b);
    assert_eq!(fs::read_to_string(collision).unwrap(), "keep");
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 3);
    let bytes = fs::read(&a).unwrap();
    assert_eq!(bytes, fs::read(root.path().join("session.json")).unwrap());
    assert_eq!(serde_json::from_slice::<Session>(&bytes).unwrap(), *session);
    assert!(SessionStore::export_snapshot(session, "../bad").is_err());
    session.desktop.backup.directory = Some("relative".into());
    assert!(export(session).is_err());
    session.desktop.backup.directory = Some(dest);
    session.version += 1;
    assert!(export(session).is_err());
}

#[test]
fn named_workspace_keeps_independent_tabs_and_reversible_layout_after_restart() {
    use xfm_core::{NamedWorkspace, WorkspaceLayout};
    let root = tempdir().unwrap();
    let (store, mut load) = SessionStore::open(root.path()).unwrap();
    let original = WorkspaceLayout {
        active: 1,
        dual: true,
        stacked: true,
        split: 0.38,
        stacked_split: 0.71,
        panes: ["源文件", "临时离线"].map(|name| PaneState {
            tabs: vec![TabState {
                path: root.path().join(name),
                locked: true,
                group: "开发".into(),
                group_member: Some(3),
                alias: name.into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    };
    let mut other = original.clone();
    other.dual = false;
    other.active = 0;
    other.panes[0].tabs[0].path = root.path().to_owned();
    let collection = std::sync::Arc::make_mut(&mut load.session.workspaces);
    assert!(collection.validate_name("  ", None).is_err());
    assert!(collection.validate_name(&"字".repeat(49), None).is_err());
    collection.saved.push(NamedWorkspace {
        name: "XFM 开发".into(),
        shortcut: "ctrl-alt-1".into(),
        layout: original.clone(),
    });
    assert!(collection.validate_name(" xfm 开发 ", None).is_err());
    assert!(collection.validate_name("xfm 开发", Some(0)).is_ok());
    assert_eq!(
        collection.switch(Some(0), other.clone()),
        Some(original.clone())
    );
    assert!(collection.switch(Some(99), original.clone()).is_none());
    store.save(&load.session).unwrap();
    drop(store);
    let (_, mut again) = SessionStore::open(root.path()).unwrap();
    let collection = std::sync::Arc::make_mut(&mut again.session.workspaces);
    assert_eq!(collection.switch(None, original.clone()), Some(other));
    assert_eq!(collection.saved[0].layout, original);
    assert_eq!(collection.saved[0].shortcut, "ctrl-alt-1");
    let mut old = serde_json::to_value(&collection.saved[0]).unwrap();
    old.as_object_mut().unwrap().remove("shortcut");
    let legacy: NamedWorkspace = serde_json::from_value(old).unwrap();
    assert!(legacy.shortcut.is_empty());
    assert_eq!(legacy.layout, original);
    assert!(!root.path().join("临时离线").exists());
}

#[test]
fn edited_directories_are_bounded_deduplicated_and_persisted() {
    use xfm_core::{DirectoryView, SortKey};
    let root = tempdir().unwrap();
    let (store, mut load) = SessionStore::open(root.path()).unwrap();
    let view = &mut load.session.desktop.view;
    for i in (0..129).chain([3]) {
        view.save_directory_view(DirectoryView {
            photo_group: 0,
            path: root.path().join(i.to_string()),
            mode: 2,
            icon_size: 0,
            key: SortKey::Size,
            descending: true,
            extra: Default::default(),
            columns: vec![],
        });
    }
    assert!(view.directory_view(&root.path().join("0")).is_none());
    assert_eq!(view.directory_views.len(), 128);
    let last = view.directory_views.last().unwrap().clone();
    assert_eq!(last.path, root.path().join("3"));
    store.save(&load.session).unwrap();
    drop(store);
    let (_, again) = SessionStore::open(root.path()).unwrap();
    assert_eq!(
        again.session.desktop.view.directory_view(&last.path),
        Some(&last)
    );
}

#[test]
fn clean_session_uses_preview_defaults() {
    let root = tempdir().unwrap();
    let (_, loaded) = SessionStore::open(root.path()).unwrap();
    let s = loaded.session;
    assert_eq!(s, Session::default());
    let desktop = &s.desktop;
    let view = &desktop.view;
    assert!(view.color_icons && !s.windows_file_icons && !s.macos.file_icons);
    assert!(desktop.tray_icon && desktop.close_to_tray);
    assert_eq!(s.theme, ThemeChoice::System);
    assert!(s.windows_title_path && !s.windows_title_folder_icon);
    assert!(s.macos.title_path && !s.macos.title_folder_icon);
    assert!(s.windows_taskbar_folder_name && !s.windows_taskbar_folder_icon);
    assert!(s.toolbar.large_icons && !s.toolbar.left_labels && !s.toolbar.right_labels);
    assert_eq!(view.tab_close, xfm_core::TabClose::Hover);
    assert!(view.double_click_close && !view.hidden_count && !view.folder_sizes);
    assert!(!view.full_row_selection && view.hide_lines && view.hide_stripes);
    assert!(s.dual && !s.stacked && s.file_scrollbar);
    assert!(s.sidebar_visible && !desktop.sidebar_right && view.hidden_sidebar.is_empty());
    assert!(!view.hide_collection && !view.collection_in_tools && !view.ask_collection_format);
    assert!(desktop.show_capacity && view.compact_drives);
    assert!(!desktop.direct_folder && !view.drive_one_line && view.capacity_total.is_none());
    assert!(!view.capacity_inside && !view.capacity_used && !view.capacity_percent);
    assert!(
        desktop.quick_preview
            && view.document_line_numbers
            && view.code_line_numbers
            && view.hex_line_numbers
    );
    assert_eq!(desktop.delete_mode, xfm_core::DeleteMode::Recycle);
    assert!(!desktop.confirm_move);
    assert!(s.windows_shell_menu_follows_theme && !s.windows_shell_terminals);
}

#[cfg(windows)]
#[test]
fn portable_profile_imports_once_without_touching_original() {
    let old = tempdir().unwrap();
    let new = tempdir().unwrap();
    let old_file = old.path().join("session.json");
    let bytes = br#"{"version":1,"theme":"dark","dual":false}"#;
    fs::write(&old_file, bytes).unwrap();
    let (store, mut load) = SessionStore::open_portable(new.path(), Some(old.path())).unwrap();
    assert_eq!(load.session.theme, ThemeChoice::Dark);
    assert!(!load.session.desktop.confirm_move);
    assert!(load.session.desktop.confirm_external_same_volume);
    load.session.desktop.confirm_external_same_volume = false;
    load.session.desktop.confirm_move = true;
    load.session.dual = true;
    store.save(&load.session).unwrap();
    drop(store);
    let (_, second) = SessionStore::open_portable(new.path(), Some(old.path())).unwrap();
    assert!(second.session.dual);
    assert!(second.session.desktop.confirm_move);
    assert!(!second.session.desktop.confirm_external_same_volume);
    assert_eq!(fs::read(old_file).unwrap(), bytes);
}

#[test]
fn hiding_station_keeps_its_height_and_does_not_disable_the_entry_point() {
    let root = tempdir().unwrap();
    let (store, mut loaded) = SessionStore::open(root.path()).unwrap();
    let view = &mut loaded.session.desktop.view;
    assert!(view.station_visible());
    view.station_height = Some(180);
    view.hidden_sidebar.insert("common".into());
    view.set_station_expanded(false);
    view.set_station_visible(false);
    store.save(&loaded.session).unwrap();
    let (_, mut reopened) = SessionStore::open(root.path()).unwrap();
    let view = &mut reopened.session.desktop.view;
    assert!(!view.station_visible());
    assert!(!view.hide_collection);
    assert!(!view.station_expanded());
    view.set_station_visible(true);
    assert!(view.station_visible() && view.station_expanded());
    assert_eq!(view.station_height, Some(180));
    assert!(view.hidden_sidebar.contains("common"));
}

#[test]
fn sidebar_groups_preserve_children_and_icon_preference_across_restarts() {
    let root = tempdir().unwrap();
    let (store, mut loaded) = SessionStore::open(root.path()).unwrap();
    let view = &mut loaded.session.desktop.view;
    assert!(!view.network_group_visible());
    view.hidden_sidebar.insert("volumes".into());
    assert!(view.network_group_visible());
    view.hidden_sidebar.remove("volumes");
    assert!(!view.network_group_visible());
    view.network_sidebar_group = true;
    view.hidden_sidebar
        .extend(["network", "connection:work", "cloud", "cloud:abcd"].map(String::from));
    assert!(!view.network_group_visible());
    store.save(&loaded.session).unwrap();
    let (_, mut reopened) = SessionStore::open(root.path()).unwrap();
    let view = &mut reopened.session.desktop.view;
    assert!(view.network_sidebar_group);
    view.hidden_sidebar.remove("network");
    view.hidden_sidebar.remove("cloud");
    assert!(view.network_group_visible());
    assert!(view.hidden_sidebar.contains("connection:work"));
    assert!(view.hidden_sidebar.contains("cloud:abcd"));
}

#[test]
fn station_reopens_at_saved_height_unless_explicitly_collapsed() {
    let root = tempdir().unwrap();
    let (store, mut loaded) = SessionStore::open(root.path()).unwrap();
    let view = &mut loaded.session.desktop.view;
    assert!(view.station_expanded());
    view.station_height = Some(391);
    view.collapsed_sidebar.insert("volumes".into());
    for expanded in [true, false, true] {
        loaded.session.desktop.view.set_station_expanded(expanded);
        store.save(&loaded.session).unwrap();
        let (_, reopened) = SessionStore::open(root.path()).unwrap();
        let view = &reopened.session.desktop.view;
        assert_eq!(view.station_expanded(), expanded);
        assert_eq!(view.station_height, Some(391));
        assert!(view.collapsed_sidebar.contains("volumes"));
        loaded = reopened;
    }
}

#[test]
fn older_sessions_get_default_preferences_and_new_choices_round_trip() {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("session.json"),
        br#"{"version":1,"theme":"dark","dual":false,"windows_shell_menu":false}"#,
    )
    .unwrap();
    let (store, loaded) = SessionStore::open(root.path()).unwrap();
    assert_eq!(loaded.session.rename_policy, RenamePolicy::Reject);
    assert_eq!(loaded.session.theme, ThemeChoice::Dark);
    assert!(!loaded.session.dual);
    assert!(!loaded.session.stacked);
    assert!(loaded.session.file_scrollbar);
    assert!(loaded.session.hidden_native_menu_items.is_empty());
    assert!(loaded.session.windows_title_path);
    assert!(!loaded.session.windows_hide_menu && !loaded.session.windows_title_path_left);
    assert!(!loaded.session.windows_title_folder_icon);
    assert!(!loaded.session.windows_file_icons);
    assert!(loaded.session.windows_taskbar_folder_name);
    assert!(!loaded.session.windows_taskbar_folder_icon);
    assert!(
        serde_json::to_value(&loaded.session)
            .unwrap()
            .get("windows_shell_menu")
            .is_none()
    );
    assert!(loaded.session.desktop.quick_preview);
    assert!(!loaded.session.desktop.preview.network_folders);
    assert!(loaded.session.tab_groups.is_empty());
    assert_eq!(
        loaded.session.desktop.view.tab_close,
        xfm_core::TabClose::Hover
    );
    assert!(loaded.session.desktop.view.double_click_close);
    assert!(!loaded.session.desktop.view.hidden_count);
    assert!(!loaded.session.desktop.view.collection_in_tools);
    assert_eq!(loaded.session.desktop.view.station_height, None);
    assert!(loaded.session.desktop.view.station_expanded());
    assert!(loaded.session.desktop.view.collapsed_sidebar.is_empty());
    assert!(!loaded.session.desktop.batch_folders);
    assert!(!loaded.session.desktop.batch_files);
    assert!(loaded.session.toolbar.order.is_empty());
    assert!(!loaded.session.toolbar.left_labels);
    assert!(!loaded.session.toolbar.right_labels);
    assert!(loaded.session.toolbar.large_icons);
    assert_eq!(loaded.session.toolbar.search_width, 320);
    assert!(!loaded.session.toolbar.separate_results);
    assert!(!loaded.session.toolbar.results_visible);
    assert_eq!(loaded.session.toolbar.results_right, None);
    assert_eq!(loaded.session.home_directory, None);
    let mut session = loaded.session;
    {
        use xfm_core::{TerminalClose, TerminalCursor};
        let desktop = &mut session.desktop;
        assert_eq!(desktop.terminal_close, TerminalClose::Ask);
        assert_eq!(desktop.terminal_cursor, TerminalCursor::Block);
        assert!(desktop.terminal_direct && desktop.terminal_blink);
        desktop.terminal_close = TerminalClose::Hide;
        desktop.terminal_cursor = TerminalCursor::Underline;
        desktop.terminal_blink = false;
        desktop.terminal_direct = false;
    }
    {
        let windows = &mut session.desktop.view;
        assert_eq!(windows, &xfm_core::ViewOptions::default());
        assert!(!windows.full_row_selection);
        windows.full_row_selection = true;
        assert!(!windows.folder_sizes);
        windows.folder_sizes = true;
        #[cfg(windows)]
        {
            windows.allow_multiple = true;
        }
        windows.compact_drives = false;
        windows.drive_one_line = true;
        windows.capacity_total = Some(true);
        session.desktop.direct_folder = true;
        windows.capacity_inside = true;
        windows.capacity_used = true;
        windows.capacity_percent = true;
        windows.color_icons = false;
        windows.document_line_numbers = false;
        windows.code_line_numbers = false;
        windows.hex_line_numbers = false;
        windows.collection_in_tools = true;
        windows.station_height = Some(238);
        for (i, key) in [
            xfm_core::SortKey::Created,
            xfm_core::SortKey::Attributes,
            xfm_core::SortKey::Parent,
        ]
        .into_iter()
        .enumerate()
        {
            windows.detail_columns[i] = vec![
                xfm_core::DetailColumn {
                    key,
                    width: Some(178),
                },
                xfm_core::DetailColumn {
                    key: xfm_core::SortKey::Name,
                    width: None,
                },
            ];
        }
        windows.collapsed_sidebar.insert("favorites".into());
        windows.hide_lines = false;
        windows.hide_stripes = false;
        windows.hidden_sidebar.insert("volumes".into());
    }
    session.rename_policy = RenamePolicy::RemoveUnsupported;
    session.sidebar_visible = false;
    session.dual = true;
    session.stacked = true;
    session.stacked_split = 0.65;
    session.file_scrollbar = false;
    session.hidden_native_menu_items.push("测试扩展".into());
    session.windows_title_path = false;
    session.windows_hide_menu = true;
    session.windows_title_path_left = true;
    session.windows_title_folder_icon = true;
    session.windows_file_icons = true;
    session.windows_taskbar_folder_name = false;
    session.windows_taskbar_folder_icon = true;
    session.desktop.quick_preview = false;
    session.desktop.preview.network_folders = true;
    session.desktop.batch_folders = true;
    session.rename_presets.push(xfm_core::rename::Preset {
        title: "自动编号".into(),
        rule: xfm_core::rename::Rule {
            mode: xfm_core::rename::Mode::Template,
            template: "项目_{n:auto}".into(),
            ..Default::default()
        },
    });
    session.toolbar.order = vec!["up".into(), "back".into()];
    session.toolbar.hidden.insert("delete".into());
    session.toolbar.left_labels = true;
    session.toolbar.right_labels = true;
    session.toolbar.large_icons = false;
    session.toolbar.search_width = 486;
    session.toolbar.separate_results = true;
    session.toolbar.results_visible = true;
    session.toolbar.results_right = Some(true);
    session.toolbar.results_width = 426;
    session.toolbar.results_height = 255;
    session.hidden_common_places.push("downloads".into());
    session
        .favorites
        .add(root.path().to_owned(), "测试收藏".into());
    session.desktop.view.address_navigation = true;
    session.panes[0].tree_default = true;
    session.panes[0].tabs.push(TabState {
        split_pair: Some((7, true)),
        tree_override: Some(false),
        path: root.path().to_owned(),
        locked_path: Some(root.path().join("锁定目录")),
        sort: Sort::default(),
        locked: true,
        alias: "项目".into(),
        group: "开发".into(),
        group_member: Some(3),
        color: xfm_core::TabColor::Blue,
    });
    session.panes[0].collapsed_groups.insert("开发".into());
    session.file_marks.push(xfm_core::FileMark {
        tags: vec!["work".into(), "review".into()],
        path: root.path().join("项目"),
        pinned: true,
        color: xfm_core::TabColor::Red,
    });
    session.desktop.view.tab_close = xfm_core::TabClose::Always;
    session.desktop.view.double_click_close = false;
    session.desktop.view.hidden_count = true;
    session.tab_groups.push(xfm_core::TabGroup {
        position: xfm_core::GroupPosition::End,
        name: "开发".into(),
        color: xfm_core::TabColor::Teal,
        tabs: session.panes[0].tabs.clone(),
        current: 0,
    });
    store.save(&session).unwrap();
    drop(store);
    let (_, loaded) = SessionStore::open(root.path()).unwrap();
    assert_eq!(loaded.session, session);
}

#[test]
fn restores_layout_active_tabs_and_favorite_names_from_json() {
    let root = tempdir().unwrap();
    let path = root.path().join("当前 目录");
    fs::create_dir(&path).unwrap();
    let mut session = Session {
        window: Some(WindowState {
            x: 20.,
            y: 30.,
            width: 1100.,
            height: 700.,
            maximized: true,
        }),
        active: 1,
        theme: ThemeChoice::Dark,
        ..Session::default()
    };
    session.panes[1] = PaneState {
        tabs: vec![
            TabState {
                path: root.path().to_path_buf(),
                sort: Sort::default(),
                locked: false,
                ..Default::default()
            },
            TabState {
                path: path.clone(),
                locked: true,
                sort: Sort {
                    show_hidden: true,
                    ..Sort::default()
                },
                ..Default::default()
            },
        ],
        current: 1,
        ..PaneState::default()
    };
    session.favorites.add(path.clone(), "常用目录".into());
    let (store, _) = SessionStore::open(root.path()).unwrap();
    store.save(&session).unwrap();
    drop(store);
    let (_, restored) = SessionStore::open(root.path()).unwrap();
    assert_eq!(restored.session, session);
    assert_eq!(restored.session.panes[1].tabs[1].path, path);
}

#[test]
fn native_paths_round_trip_without_replacement_characters() {
    let root = tempdir().unwrap();
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(vec![b'x', 0xff])
    };
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[b'x' as u16, 0xd800])
    };
    let path = root.path().join(name);
    let mut session = Session {
        home_directory: Some(path.clone()),
        ..Session::default()
    };
    session.favorites.add(path.clone(), "原生路径".into());
    let (store, _) = SessionStore::open(root.path()).unwrap();
    store.save(&session).unwrap();
    drop(store);
    let (_, restored) = SessionStore::open(root.path()).unwrap();
    assert_eq!(restored.session.favorites.items()[0].path, path);
    assert_eq!(restored.session.home_directory, Some(path));
}

#[test]
fn invalid_primary_uses_backup_and_is_preserved_before_new_session_is_saved() {
    let root = tempdir().unwrap();
    let (store, _) = SessionStore::open(root.path()).unwrap();
    let session = Session {
        theme: ThemeChoice::Dark,
        ..Session::default()
    };
    store.save(&session).unwrap();
    store.save(&Session::default()).unwrap();
    drop(store);
    let damaged = b"{invalid-session";
    fs::write(root.path().join("session.json"), damaged).unwrap();
    let (store, restored) = SessionStore::open(root.path()).unwrap();
    assert!(restored.warning.is_some());
    assert_eq!(restored.session.theme, ThemeChoice::Dark);
    store.save(&restored.session).unwrap();
    assert!(fs::read_dir(root.path()).unwrap().any(|entry| {
        let entry = entry.unwrap();
        entry
            .file_name()
            .to_string_lossy()
            .starts_with("session.damaged-")
            && fs::read(entry.path()).unwrap() == damaged
    }));
}

#[test]
fn unknown_version_is_preserved_and_a_second_instance_cannot_write() {
    let root = tempdir().unwrap();
    let json = br#"{"version":99}"#;
    fs::write(root.path().join("session.json"), json).unwrap();
    let (first, state) = SessionStore::open(root.path()).unwrap();
    assert!(state.warning.is_some());
    assert!(first.save(&Session::default()).is_err());
    let (second, _) = SessionStore::open(root.path()).unwrap();
    assert!(second.save(&Session::default()).is_err());
    assert_eq!(fs::read(root.path().join("session.json")).unwrap(), json);
}

#[test]
fn favorites_manage_labels_and_order_without_touching_directories() {
    let root = tempdir().unwrap();
    let dir = root.path().join("我的文件");
    fs::create_dir(&dir).unwrap();
    let disconnected = PathBuf::from("暂时离线");
    let mut favorites = FavoriteList::default();
    assert!(favorites.add(dir.clone(), "初始".into()));
    assert!(favorites.add(disconnected.clone(), "外置卷".into()));
    assert!(!favorites.add(dir.clone(), "重复".into()));
    assert!(favorites.rename(&dir, "工作".into()));
    assert!(favorites.shift(&disconnected, -1));
    assert_eq!(favorites.items()[0].path, disconnected);
    assert_eq!(favorites.items()[1].name, "工作");
    assert!(favorites.remove(&dir));
    assert!(dir.is_dir());
}

#[cfg(windows)]
#[test]
fn menu_mode_and_pin_groups_survive_sessions_without_reusing_legacy_flag() {
    let mut s: Session =
        serde_json::from_str(r#"{"windows_shell_menu":true,"menu_order":["ext:Archive","more"]}"#)
            .unwrap();
    assert!(!s.windows_native_menu);
    assert!(s.menu_blocked.is_empty() && !s.menu_checked);
    s.menu_blocked.insert(
        "5B69A6B4-393B-459C-8EBB-214237A9E7AC".into(),
        "Bandizip".into(),
    );
    s.menu_checked = true;
    assert!(s.menu_groups.is_empty());
    s.windows_native_menu = true;
    s.menu_groups
        .insert("ext:Archive".to_owned(), "Bandizip".to_owned());
    let saved = serde_json::to_value(&s).unwrap();
    assert!(saved.get("windows_shell_menu").is_none());
    let loaded: Session = serde_json::from_value(saved).unwrap();
    assert!(loaded.windows_native_menu);
    assert_eq!(loaded.menu_blocked, s.menu_blocked);
    assert!(loaded.menu_checked);
    assert_eq!(loaded.menu_order, s.menu_order);
    assert_eq!(loaded.menu_groups, s.menu_groups);
}
