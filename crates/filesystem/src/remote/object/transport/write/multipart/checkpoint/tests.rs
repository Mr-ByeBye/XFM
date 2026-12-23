use super::*;
use crate::remote::object::Connection;
use xfm_core::BucketProfile;

fn connection(access: &str, secret: &str, bucket: &str) -> Connection {
    Connection::new(
        BucketProfile {
            bucket: bucket.into(),
            region: "auto".into(),
            endpoint: "https://example.invalid".into(),
            prefix: "root/".into(),
            ..Default::default()
        },
        access.into(),
        secret.into(),
        String::new(),
    )
    .unwrap()
}

fn parts() -> Parts {
    Parts {
        size: 9,
        width: 4,
        digests: vec![[0; 32], [1; 32], [2; 32]],
    }
}
const KEY: &str = "root/sub/a.jpg";
const WHEN: SystemTime = SystemTime::UNIX_EPOCH;

#[cfg(windows)]
#[test]
fn explicit_resume_accepts_only_the_equivalent_windows_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let src = root.join("测试 1.jpg");
    let other = root.join("测试 2.jpg");
    let data = b"123456789";
    fs::write(&src, data).unwrap();
    fs::write(&other, data).unwrap();
    let alias = alternate_source(&src).unwrap();
    assert_eq!(alternate_source(&alias).unwrap(), src);
    let mtime = src.metadata().unwrap().modified().unwrap();
    let profile = connection("access", "secret", "fixture");
    let client = Client::new(&profile).unwrap();
    let mut original = parts();
    original.digests = data
        .chunks(4)
        .map(|bytes| Sha256::digest(bytes).into())
        .collect();
    let mut changed = parts();
    changed.digests.clone_from(&original.digests);
    changed.digests[1][0] ^= 1;
    for (saved, selected) in [(&src, &alias), (&alias, &src)] {
        let mut j = Journal::open(root, &client, saved, KEY, &original, mtime).unwrap();
        j.start("example").unwrap();
        drop(j);
        let item = pending(root, &client, "root/", &Progress::default())
            .unwrap()
            .items
            .pop()
            .unwrap();
        let resume = |path: &Path, parts: &Parts| {
            Journal::open_matching(root, &client, path, KEY, parts, mtime, &item)
        };
        assert!(resume(&other, &original).is_err());
        assert!(resume(selected, &changed).is_err());
        resume(selected, &original).unwrap().finish().unwrap();
    }
}

#[cfg(windows)]
#[test]
fn alternate_source_rejects_device_paths_and_ambiguous_components() {
    for (normal, extended) in [
        (r"C:\dir\a.txt", r"\\?\C:\dir\a.txt"),
        (r"\\host\share\dir\a.txt", r"\\?\UNC\host\share\dir\a.txt"),
    ] {
        assert_eq!(
            alternate_source(Path::new(normal)).unwrap(),
            Path::new(extended)
        );
        assert_eq!(
            alternate_source(Path::new(extended)).unwrap(),
            Path::new(normal)
        );
    }
    for path in [
        r"a.txt",
        r"C:a.txt",
        r"C:\dir\..\a.txt",
        r"C:\a.txt:stream",
        r"\\?\C:\a.txt.",
        r"C:\dir \a.txt",
        r"\\.\C:\a.txt",
        r"\\?\GLOBALROOT\Device\a.txt",
    ] {
        assert!(alternate_source(Path::new(path)).is_none(), "{path}");
    }
}

#[test]
fn legacy_registration_and_stale_upload_tokens_are_checked() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let src = root.join("private-source-name");
    let profile = connection("fixture-access", "fixture-secret", "fixture");
    let client = Client::new(&profile).unwrap();
    let options = Progress::default();
    let list = || pending(root, &client, "root/", &options).unwrap().items;
    let open = || Journal::open(root, &client, &src, KEY, &parts(), WHEN).unwrap();
    let mut j = open();
    let file = j.path.with_extension("pending");
    assert!(file.is_file());
    j.start("id-1").unwrap();
    j.append("\"first\"").unwrap();
    assert!(list().is_empty());
    drop(j);
    fs::remove_file(&file).unwrap();
    assert!(list().is_empty());
    assert_eq!(open().id, "id-1");
    let raw = fs::read(&file).unwrap();
    for s in ["private-source-name", "fixture-access", "fixture-secret"] {
        assert!(!raw.windows(s.len()).any(|v| v == s.as_bytes()));
    }
    let item = list().pop().unwrap();
    assert_eq!(
        (item.confirmed, item.parts, item.width(), item.size),
        (4, 1, 4, 9)
    );
    let mut wrong = item.clone();
    wrong.key = "root/sub/b.jpg".into();
    assert!(reopen(root, &client, &wrong).is_err());
    let mut changed = parts();
    changed.digests[1][2] ^= 1;
    assert!(Journal::open_matching(root, &client, &src, KEY, &changed, WHEN, &item).is_err());
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    let mut j = Journal::open_matching(root, &client, &src, KEY, &parts(), WHEN, &item).unwrap();
    assert!(reopen(root, &client, &item).is_err());
    j.start("id-2").unwrap();
    j.append("\"first\"").unwrap();
    drop(j);
    assert!(reopen(root, &client, &item).is_err());
    let current = list().pop().unwrap();
    reopen(root, &client, &current).unwrap().finish().unwrap();
    assert!(reopen(root, &client, &current).is_err());
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn authenticated_scope_rejects_foreign_manifests_and_corruption() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let profile = connection("access", "secret", "fixture");
    let client = Client::new(&profile).unwrap();
    let options = Progress::default();
    let mut j = Journal::open(root, &client, &root.join("source"), KEY, &parts(), WHEN).unwrap();
    j.start("upload").unwrap();
    let path = j.path.with_extension("pending");
    drop(j);
    let fresh = connection("access", "secret", "fixture");
    let item = pending(root, &Client::new(&fresh).unwrap(), "root/sub/", &options)
        .unwrap()
        .items
        .pop()
        .unwrap();
    assert!(
        pending(root, &client, "root/else/", &options)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(pending(root, &client, "", &options).is_err());
    for profile in [
        connection("access-2", "secret", "fixture"),
        connection("access", "secret-2", "fixture"),
        connection("access", "secret", "fixture-2"),
    ] {
        let foreign = Client::new(&profile).unwrap();
        assert!(
            pending(root, &foreign, "root/", &options)
                .unwrap()
                .items
                .is_empty()
        );
        assert!(reopen(root, &foreign, &item).is_err());
    }
    let mut raw = fs::read(&path).unwrap();
    raw[0] ^= 1;
    fs::write(path, raw).unwrap();
    assert!(
        pending(root, &client, "root/", &options)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(reopen(root, &client, &item).is_err());
    options.cancel();
    assert!(pending(root, &client, "root/", &options).is_err());
}
