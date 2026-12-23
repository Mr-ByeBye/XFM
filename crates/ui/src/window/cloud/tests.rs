use super::*;

#[cfg(windows)]
const ROOT: &str = r"C:\Cloud";
#[cfg(not(windows))]
const ROOT: &str = "/Users/test/Library/CloudStorage/GoogleDrive-test";
#[cfg(windows)]
const OTHER_CASE: &str = r"c:\CLOUD";
#[cfg(not(windows))]
const OTHER_CASE: &str = "/Users/test/Library/CloudStorage/googledrive-test";

fn root(id: &str, path: &str) -> CloudRoot {
    CloudRoot {
        path: path.into(),
        provider: "Google Drive".into(),
        registration: id.into(),
    }
}
#[test]
fn cloud_presentations_keep_real_paths_and_alias_priority() {
    for (raw, brand) in [
        (
            "/Users/test/Library/Mobile Documents/com~apple~CloudDocs",
            "iCloud Drive",
        ),
        (
            "/Users/test/Library/CloudStorage/GoogleDrive-personal@example.org",
            "Google Drive",
        ),
    ] {
        let mut catalog = Catalog::default();
        catalog.replace(vec![CloudRoot {
            provider: brand.into(),
            ..root("account", raw)
        }]);
        let state = State {
            rows: catalog.rows(&[]),
            ..Default::default()
        };
        let mut tab = crate::tab::DirectoryTab::new(1, raw.into());
        assert_eq!(state.tab_title(&tab), brand);
        assert_eq!(tab.address(), raw);
        tab.alias = "Personal".into();
        assert_eq!(state.tab_title(&tab), "Personal");
        let sub = Path::new(raw).join("Photos").join("2026");
        let (cloud, parts) = state.path_parts(&sub);
        assert_eq!(cloud.unwrap().label, brand);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], Path::new(raw));
        assert_eq!(parts[2], sub);
        assert!(
            state
                .ancestor(&PathBuf::from(format!("{raw}-old")))
                .is_none()
        );
    }
}
fn bookmark() -> CloudBookmark {
    CloudBookmark {
        path: ROOT.into(),
        alias: "资料".into(),
        identity: "volume-directory".into(),
        registration: Some("first".into()),
    }
}

#[test]
fn multiple_accounts_hide_restore_and_keep_favorites_independent() {
    let mut c = Catalog::default();
    assert!(c.rows(&[]).is_empty());
    c.replace(vec![root("first", ROOT), root("second", "/other/cloud")]);
    assert_eq!(c.rows(&[])[1].label, "Google Drive (2)");
    c.links.hidden.push("first".into());
    assert_eq!(c.rows(&[]).len(), 1);
    c.links.hidden.clear();
    c.links.save(None, bookmark()).unwrap();
    assert_eq!(c.rows(&[]).len(), 2);
    assert_eq!(c.rows(&[])[0].label, "资料");
    assert_eq!(
        c.rows(&[PathBuf::from(OTHER_CASE)])[0].offline,
        cfg!(windows)
    );
    assert!(c.rows(&[bookmark().path])[0].offline);
    assert!(!c.rows(&[])[0].offline);
    c.links.saved.clear();
    assert_eq!(c.rows(&[])[0].label, "Google Drive");
}

#[test]
fn disconnected_or_reassigned_registration_never_inherits_the_saved_identity() {
    let mut c = Catalog::default();
    let original = root("first", ROOT);
    c.replace(vec![original.clone()]);
    c.replace(vec![]);
    assert!(c.rows(&[])[0].offline);
    c.replace(vec![original]);
    assert!(!c.rows(&[])[0].offline);
    c.links.save(None, bookmark()).unwrap();
    c.replace(vec![root(
        "other",
        if cfg!(windows) { OTHER_CASE } else { ROOT },
    )]);
    let rows = c.rows(&[]);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].offline);
    assert_ne!(rows[0].label, "资料");
    assert_eq!(rows[0].registration.as_deref(), Some("first"));
}

#[test]
fn bounded_relocation_and_alias_edits_do_not_overwrite_a_newer_edit() {
    let mut links = Links::default();
    let old = bookmark();
    links.save(None, old.clone()).unwrap();
    let mut next = old.clone();
    next.alias = "新".into();
    next.path = "/other/new".into();
    assert!(links.save(None, next.clone()).is_err());
    links.save(Some(&old), next.clone()).unwrap();
    assert!(links.save(Some(&old), old.clone()).is_err());
    assert_eq!(links.saved, vec![next]);
    for n in 1..64 {
        links
            .save(
                None,
                CloudBookmark {
                    identity: n.to_string(),
                    path: format!("/other/{n}").into(),
                    ..old.clone()
                },
            )
            .unwrap();
    }
    assert!(
        links
            .save(
                None,
                CloudBookmark {
                    identity: "extra".into(),
                    ..old
                }
            )
            .is_err()
    );
    assert_eq!(links.saved.len(), 64);
}

#[test]
fn sync_warning_matches_whole_components_and_masks_default_email() {
    let root = Path::new(ROOT);
    assert!(within(&root.join("目录").join("a"), root));
    assert_eq!(
        within(&Path::new(OTHER_CASE).join("目录"), root),
        cfg!(windows)
    );
    assert!(!within(&root.with_file_name("CloudX").join("a"), root));
    assert!(!local_name(&root.join("name@example.com")).contains('@'));
}
