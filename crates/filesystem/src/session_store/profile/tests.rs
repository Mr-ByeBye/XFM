use super::*;
use crate::app_lock::AppLock;
use tempfile::tempdir;
fn resolve(base: &Path) -> Profile {
    Profile::resolve(
        Some(base.join("Local/XFM")),
        Some(base.join("config")),
        None,
    )
    .unwrap()
}

#[test]
fn fresh_install_empty_folder_and_explicit_profile_never_import() {
    let tmp = tempdir().unwrap();
    let base = tmp.path();
    let portable = base.join("config");
    assert_eq!(resolve(base).root, base.join("Local/XFM"));
    assert!(!portable.exists());
    fs::create_dir(&portable).unwrap();
    assert!(!resolve(base).portable);
    for name in [BACKUP, PRIMARY, crate::app_lock::RECORD] {
        fs::write(portable.join(name), b"invalid").unwrap();
        assert!(resolve(base).portable);
        let explicit =
            Profile::resolve(None, Some(portable.clone()), Some(base.join("isolated"))).unwrap();
        assert!(!explicit.portable && explicit.target.is_none());
        fs::remove_file(portable.join(name)).unwrap();
    }
}

fn create(path: &Path) -> Session {
    let (store, mut load) = SessionStore::open(path).unwrap();
    store.save(&load.session).unwrap();
    load.session.dual = !load.session.dual;
    store.save(&load.session).unwrap();
    load.session
}
#[test]
fn network_snapshots_do_not_block_profile_changes_or_allow_unknown_files() {
    let tmp = tempdir().unwrap();
    let profile = resolve(tmp.path());
    let session = create(&profile.root);
    let path = tmp.path().join("share");
    crate::network::save(&profile.root, &path, &Default::default()).unwrap();
    assert!(!profile.inspect().unwrap());
    crate::network::forget(&profile.root, &path).unwrap();
    assert!(!profile.inspect().unwrap());
    let other = profile.root.join("network/other.txt");
    fs::write(&other, "unrelated").unwrap();
    assert!(profile.inspect().is_err());
    fs::remove_file(other).unwrap();
    crate::network::save(&profile.root, &path, &Default::default()).unwrap();
    profile.commit(&session, false).unwrap();
    assert!(resolve(tmp.path()).portable);
}

#[test]
fn round_trip_preserves_session_backup_language_and_password() {
    let tmp = tempdir().unwrap();
    let base = tmp.path();
    let local = base.join("Local/XFM");
    let original = create(&local);
    let backup = fs::read(local.join(BACKUP)).unwrap();
    fs::create_dir(local.join("lang")).unwrap();
    fs::write(local.join("lang/custom.json"), b"{}").unwrap();
    let pass = "test-password";
    AppLock::primary_profile(&local)
        .update("", Some(pass))
        .unwrap();
    for portable in [false, true] {
        let p = resolve(base);
        assert_eq!(p.portable, portable);
        assert!(!p.inspect().unwrap());
        assert!(p.request(original.clone(), false));
        p.after_shutdown(&xfm_platform_windows::Windows)
            .unwrap()
            .unwrap();
        assert!(!p.root.join(PRIMARY).exists());
        assert!(local.join(HISTORY).is_dir());
        assert!(!base.join("config").join(HISTORY).exists());
        if portable {
            assert!(!base.join("config").exists());
        }
        let active = resolve(base);
        assert_ne!(active.portable, portable);
        let (_, load) = SessionStore::open(&active.root).unwrap();
        assert_eq!(load.session, original);
        assert_eq!(fs::read(active.root.join(BACKUP)).unwrap(), backup);
        assert_eq!(
            fs::read(active.root.join("lang/custom.json")).unwrap(),
            b"{}"
        );
        AppLock::primary_profile(&active.root).verify(pass).unwrap();
    }
    let folders = fs::read_dir(local.join(HISTORY))
        .unwrap()
        .map(|d| d.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(folders.len(), 2);
    for name in ["config", "user"] {
        let archived = folders
            .iter()
            .find_map(|d| {
                let path = d.join(name);
                path.is_dir().then_some(path)
            })
            .unwrap();
        assert_eq!(fs::read(archived.join(BACKUP)).unwrap(), backup);
        assert!(!archived.join(HISTORY).exists());
        AppLock::primary_profile(&archived).verify(pass).unwrap();
    }
}

#[test]
fn existing_target_backed_up_and_locks_and_failed_saves_block_migration() {
    let tmp = tempdir().unwrap();
    let base = tmp.path();
    let source = base.join("config");
    let current = create(&source);
    let p = resolve(base);
    let target = p.target.as_ref().unwrap();
    create(target);
    fs::write(target.join(PRIMARY), b"old").unwrap();
    assert!(p.inspect().unwrap());
    for dir in [&source, target] {
        let other = AppLock::open(dir, false).unwrap();
        assert!(p.commit(&current, true).is_err());
        drop(other);
        let lock = exclusive(&dir.join("session.lock")).unwrap();
        assert!(p.commit(&current, true).is_err());
        drop(lock);
    }
    fs::create_dir(source.join("updates")).unwrap();
    fs::write(source.join("updates/pending"), b"update").unwrap();
    assert!(p.inspect().is_err());
    fs::remove_file(source.join("updates/pending")).unwrap();
    assert!(p.commit(&Session::default(), true).is_err());
    fs::write(source.join("other.txt"), b"unrelated").unwrap();
    assert!(p.inspect().is_err());
    fs::remove_file(source.join("other.txt")).unwrap();
    assert_eq!(fs::read(target.join(PRIMARY)).unwrap(), b"old");
    assert!(p.commit(&current, false).is_err());
    p.commit(&current, true).unwrap();
    let mut archives = fs::read_dir(target.join(HISTORY)).unwrap();
    let saved = archives.next().unwrap().unwrap().path();
    assert!(archives.next().is_none());
    assert_eq!(fs::read(saved.join("user").join(PRIMARY)).unwrap(), b"old");
    assert_eq!(
        fs::read(saved.join("config").join(PRIMARY)).unwrap(),
        encode(&current).unwrap()
    );
    assert_eq!(fs::read_dir(base).unwrap().count(), 1);
    assert_eq!(
        fs::read(target.join(PRIMARY)).unwrap(),
        encode(&current).unwrap()
    );
}

#[test]
fn cannot_retire_open_source_rolls_back_both_profiles() {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = tempdir().unwrap();
    let base = tmp.path();
    let src = base.join("config");
    let session = create(&src);
    let profile = resolve(base);
    let dst = profile.target.as_ref().unwrap();
    create(dst);
    fs::write(dst.join(PRIMARY), b"original").unwrap();
    fs::create_dir(src.join("search")).unwrap();
    let busy = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(src.join("search/live.idx"))
        .unwrap();
    assert!(profile.commit(&session, true).is_err());
    assert_eq!(fs::read(dst.join(PRIMARY)).unwrap(), b"original");
    assert_eq!(
        fs::read(src.join(PRIMARY)).unwrap(),
        encode(&session).unwrap()
    );
    assert!(resolve(base).portable);
    drop(busy);
    profile.commit(&session, true).unwrap();
    assert!(!resolve(base).portable);
}

#[test]
fn protected_target_rejected_and_portable_appearance_does_not_clobber() {
    let tmp = tempdir().unwrap();
    let base = tmp.path();
    let local = base.join("Local/XFM");
    let local_session = create(&local);
    let initial = resolve(base);
    let portable_session = create(&base.join("config"));
    assert!(initial.commit(&local_session, false).is_err());
    fs::write(local.join(crate::app_lock::RECORD), b"password").unwrap();
    assert!(resolve(base).commit(&portable_session, true).is_err());
    assert_eq!(
        fs::read(local.join(crate::app_lock::RECORD)).unwrap(),
        b"password"
    );
}
