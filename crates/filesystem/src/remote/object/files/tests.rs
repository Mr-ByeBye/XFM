use super::*;

#[test]
fn ftp_saved_profiles_bind_tls_and_data_mode_without_persisting_login() {
    use xfm_core::{FtpOptions, FtpSecurity};
    let location = Location::ftp(
        "ftps://localhost",
        "test-user",
        "test-secret".into(),
        FtpOptions::default(),
    )
    .unwrap();
    let connection = Connection::named_files(location, "test", true).unwrap();
    let profile = connection.profile();
    assert_eq!(profile.endpoint, "ftps://localhost/");
    let json = serde_json::to_string(profile).unwrap();
    assert!(!json.contains("test-user") && !json.contains("test-secret"));
    let restored = Connection::restore_files(
        serde_json::from_str(&json).unwrap(),
        "test-user",
        "test-secret".into(),
    )
    .unwrap();
    assert_eq!(restored.profile(), profile);
    assert!(!restored.is_read_only());
    assert!(restored.access("").can_write());
    assert_eq!(target(restored.profile()), target(profile));
    for option in [
        FtpOptions {
            writable: true,
            ..Default::default()
        },
        FtpOptions {
            security: FtpSecurity::Plain,
            active: false,
            ..Default::default()
        },
        FtpOptions {
            security: FtpSecurity::ImplicitTls,
            active: false,
            ..Default::default()
        },
        FtpOptions {
            active: true,
            ..Default::default()
        },
    ] {
        let mut changed = profile.clone();
        changed.ftp = Some(option);
        assert_ne!(target(profile), target(&changed));
    }
    let mut unsafe_profile = profile.clone();
    unsafe_profile.read_only = false;
    assert!(Connection::restore_files(unsafe_profile, "test-user", "test-secret".into()).is_err());
}
use batch::{Meter, Plan};
use std::{
    io::{BufRead, BufReader, Read},
    net::TcpListener,
    thread,
};

const SELF: &str = r#"<response><href>/base/d/</href><propstat><status>HTTP/1.1 200 OK</status><prop><resourcetype><collection/></resourcetype><getetag>"dir"</getetag></prop></propstat></response>"#;
const CHILD: &str = r#"<response><href>/base/d/a.txt</href><propstat><status>HTTP/1.1 200 OK</status><prop><resourcetype/><getcontentlength>3</getcontentlength><getetag>"v1"</getetag></prop></propstat></response>"#;
fn xml(body: &str) -> String {
    format!(r#"<multistatus xmlns="DAV:">{body}</multistatus>"#)
}
fn fixture(steps: Vec<(&'static str, u16, String)>) -> (Connection, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut loc = Location::parse("https://localhost/base/", "", String::new()).unwrap();
    loc.url = Url::parse(&format!("http://{}/base/", listener.local_addr().unwrap())).unwrap();
    let c = Connection::files(loc).unwrap();
    let worker = thread::spawn(move || {
        for (request, status, body) in steps {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut r = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(r.read_line(&mut headers).unwrap() > 0)
            }
            assert!(headers.starts_with(request), "{headers}");
            let lower = headers.to_lowercase();
            let length = lower
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .map_or(0, |n| n.parse().unwrap());
            let mut payload = vec![0; length];
            r.read_exact(&mut payload).unwrap();
            if request.starts_with("PUT") && status == 201 {
                assert!(lower.contains("if-none-match: *"));
                assert_eq!(payload, b"abc")
            }
            if request.starts_with("MOVE") {
                assert!(lower.contains("overwrite: f"));
                assert!(lower.contains("destination: http://127.0.0.1:"))
            }
            if request.starts_with("DELETE") {
                assert!(lower.contains("if-match: "));
                if body == "expect-wildcard" {
                    assert!(lower.contains("if-match: *\r\n"));
                } else if request == "DELETE /base/d/" {
                    assert!(lower.contains("if-match: \"dir\""));
                }
                if status == 412 {
                    assert!(lower.contains("if-match: \"v1\""))
                }
            }
            let (extra, body) = body
                .split_once("\n--body--\n")
                .unwrap_or(("", body.as_str()));
            let size = if request.starts_with("HEAD") && body == "no-length" {
                String::new()
            } else {
                format!("Content-Length: {}\r\n", body.len())
            };
            write!(
                socket,
                "HTTP/1.1 {status} Test\r\n{size}{extra}Connection: close\r\n\r\n"
            )
            .unwrap();
            if !request.starts_with("HEAD") {
                socket.write_all(body.as_bytes()).unwrap();
            }
        }
    });
    (c, worker)
}
fn folder(c: &Connection) -> Object {
    Object {
        rights: Default::default(),
        name: "d".into(),
        folder: true,
        key: "d/".into(),
        owner: c.profile.id.clone(),
        etag: Some("\"dir\"".into()),
        size: 0,
        modified: None,
    }
}
#[test]
fn dav_recursive_transfer_conflict_and_postorder_delete() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let full = xml(&format!("{SELF}{CHILD}"));
    let (c, worker) = fixture(vec![
        ("PROPFIND /base/d/", 207, full.clone()),
        ("GET /base/d/a.txt", 200, "abc".into()),
        ("PROPFIND /base/d/", 207, full.clone()),
        ("PROPFIND /base/d/", 207, full),
        ("DELETE /base/d/a.txt", 204, String::new()),
        ("PROPFIND /base/d/", 207, xml(SELF)),
        ("DELETE /base/d/", 204, String::new()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let m = Meter::default();
    let download = || {
        Plan::prepare(
            c.clone(),
            String::new(),
            vec![Change::Fetch(folder(&c))],
            Some(dir.path().into()),
            &m,
        )
    };
    assert!(download().unwrap().execute(&m).unwrap().is_none());
    assert_eq!(std::fs::read(dir.path().join("d/a.txt")).unwrap(), b"abc");
    assert_eq!(m.stats().3, 3);
    assert_eq!(
        download().err().unwrap().kind(),
        io::ErrorKind::AlreadyExists
    );
    let plan = Plan::prepare(
        c.clone(),
        String::new(),
        vec![Change::Delete(folder(&c))],
        None,
        &m,
    )
    .unwrap();
    assert_eq!(plan.count(), 2);
    assert!(plan.execute(&m).unwrap().is_none());
    worker.join().unwrap();
}
#[test]
fn dav_upload_optional_head_and_safe_error_details() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("头像.png");
    std::fs::write(&file, b"abc").unwrap();
    for (put, head, length, body, expected) in [
        (200, 405, "no-length", "abc", None),
        (204, 501, "no-length", "abc", None),
        (201, 200, "no-length", "abc", None),
        (201, 200, "", "abc", None),
        (201, 200, "", "", Some("WebDAV GET HTTP 200")),
        (201, 403, "no-length", "bad", Some("WebDAV GET HTTP 200")),
        (201, 404, "no-length", "ab", Some("WebDAV GET HTTP 200")),
    ] {
        let mut steps = vec![
            ("PROPFIND /base/", 207, xml("")),
            ("PUT /base/.xfm-", put, String::new()),
            ("HEAD /base/.xfm-", head, length.into()),
            ("GET /base/.xfm-", 200, body.to_owned()),
        ];
        if expected.is_none() {
            steps.push(("MOVE /base/.xfm-", 201, String::new()));
        }
        let (c, w) = fixture(steps);
        let m = Meter::default();
        let plan = Plan::prepare(
            c,
            String::new(),
            vec![Change::Upload(file.clone())],
            None,
            &m,
        )
        .unwrap();
        let failure = plan.execute(&m).unwrap();
        assert_eq!(failure.is_none(), expected.is_none());
        assert_eq!(failure.and_then(|f| f.dav_failure()).as_deref(), expected);
        w.join().unwrap();
    }
    let (c, w) = fixture(vec![
        ("PROPFIND /base/", 207, xml("")),
        ("PUT /base/.xfm-", 201, String::new()),
        ("HEAD /base/.xfm-", 200, "ab".into()),
    ]);
    let m = Meter::default();
    let plan = Plan::prepare(c, String::new(), vec![Change::Upload(file)], None, &m).unwrap();
    assert_eq!(
        plan.execute(&m).unwrap().unwrap().dav_failure().as_deref(),
        Some("WebDAV HEAD HTTP 200")
    );
    w.join().unwrap();
}

#[test]
fn dav_upload_surfaces_denial_without_a_test_write() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (c, w) = fixture(vec![
        ("PROPFIND /base/", 207, xml("")),
        ("PUT /base/.xfm-", 403, String::new()),
    ]);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("real.txt");
    std::fs::write(&file, b"abc").unwrap();
    let meter = Meter::default();
    assert!(c.access("").can_write());
    let plan = Plan::prepare(
        c.clone(),
        String::new(),
        vec![Change::Upload(file.clone())],
        None,
        &meter,
    )
    .unwrap();
    let failed = plan.execute(&meter).unwrap().unwrap();
    assert_eq!(failed.first_error(), Some(io::ErrorKind::PermissionDenied));
    assert_eq!(std::fs::read(file).unwrap(), b"abc");
    assert!(c.access("another/").can_write());
    w.join().unwrap();
}

#[test]
fn dav_upload_and_native_move_do_not_clobber() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (c, w) = fixture(vec![
        ("PROPFIND /base/", 207, xml("")),
        ("MKCOL /base/x/", 201, String::new()),
        ("MKCOL /base/y/", 201, String::new()),
        ("PROPFIND /base/", 207, xml("")),
        ("PUT /base/.xfm-", 201, String::new()),
        ("HEAD /base/.xfm-", 200, "abc".into()),
        ("MOVE /base/.xfm-", 201, String::new()),
        ("PROPFIND /base/", 207, xml(SELF)),
        ("MOVE /base/d/", 412, String::new()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.txt");
    std::fs::write(&file, b"abc").unwrap();
    let run = |v| {
        let m = Meter::default();
        Plan::prepare(c.clone(), String::new(), v, None, &m)
            .unwrap()
            .execute(&m)
            .unwrap()
    };
    assert!(run(vec![Change::Folder("x".into()), Change::Folder("y".into())]).is_none());
    assert!(run(vec![Change::Upload(file)]).is_none());
    assert_eq!(
        run(vec![Change::Rename(folder(&c), "target".into())])
            .unwrap()
            .first_error(),
        Some(io::ErrorKind::AlreadyExists)
    );
    w.join().unwrap()
}
#[test]
fn dav_delete_requires_consent_before_any_child_and_never_silently_downgrades() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let missing = SELF.replace(r#"<getetag>"dir"</getetag>"#, "");
    let weak = SELF.replace("\"dir\"", "W/\"dir\"");
    let (c, worker) = fixture(vec![
        ("PROPFIND /base/d/", 207, xml(&format!("{CHILD}{missing}"))),
        ("PROPFIND /base/d/", 207, xml(&format!("{weak}{CHILD}"))),
        ("PROPFIND /base/d/", 207, xml(SELF)),
        ("PROPFIND /base/d/", 207, xml(&missing)),
        ("MKCOL /base/z/", 201, String::new()),
    ]);
    let m = Meter::default();
    let prepare = || {
        Plan::prepare(
            c.clone(),
            String::new(),
            vec![Change::Delete(folder(&c))],
            None,
            &m,
        )
    };
    for err in [
        prepare().unwrap().execute(&m).err().unwrap(),
        prepare().unwrap().execute(&m).err().unwrap(),
        prepare().unwrap().execute(&m).err().unwrap(),
    ] {
        assert!(
            err.get_ref()
                .is_some_and(|e| e.is::<DirectoryVersionRequired>())
        );
    }
    let p = Progress::default();
    c.with_files(&p, |s| s.mkdir("z/", &p)).unwrap();
    worker.join().unwrap();
}

#[test]
fn dav_confirmed_directory_delete_rechecks_and_retries_require_new_consent() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let missing = SELF.replace(r#"<getetag>"dir"</getetag>"#, "");
    let weak = SELF.replace("\"dir\"", "W/\"dir\"");
    let (c, worker) = fixture(vec![
        ("PROPFIND /base/d/", 207, xml(&missing)),
        ("PROPFIND /base/d/", 207, xml(&missing)),
        ("DELETE /base/d/", 204, "expect-wildcard".into()),
        ("PROPFIND /base/d/", 207, xml(&format!("{weak}{CHILD}"))),
        ("DELETE /base/d/a.txt", 204, String::new()),
        ("PROPFIND /base/d/", 207, xml(SELF)),
        ("DELETE /base/d/", 204, String::new()),
        ("PROPFIND /base/d/", 207, xml(&missing)),
        ("PROPFIND /base/d/", 207, xml(&format!("{missing}{CHILD}"))),
        ("PROPFIND /base/d/", 207, xml(&missing)),
        ("PROPFIND /base/d/", 403, String::new()),
        ("MKCOL /base/z/", 201, String::new()),
    ]);
    let m = Meter::default();
    let confirmed = || {
        let mut plan = Plan::prepare(
            c.clone(),
            String::new(),
            vec![Change::Delete(folder(&c))],
            None,
            &m,
        )
        .unwrap();
        assert_eq!(plan.delete_folders(), 1);
        assert_eq!(plan.unversioned_folders(), 1);
        plan.confirm_unversioned_folders();
        plan
    };
    assert!(confirmed().execute(&m).unwrap().is_none());
    let tree = confirmed();
    assert_eq!(tree.count(), 2);
    assert!(tree.execute(&m).unwrap().is_none());
    for kind in [
        io::ErrorKind::DirectoryNotEmpty,
        io::ErrorKind::PermissionDenied,
    ] {
        let retry = confirmed().execute(&m).unwrap().unwrap();
        assert_eq!(retry.first_error(), Some(kind));
        assert!(retry.execute(&m).is_err());
    }
    let p = Progress::default();
    c.with_files(&p, |s| s.mkdir("z/", &p)).unwrap();
    worker.join().unwrap();
}

#[test]
fn dav_rejects_incomplete_listing_and_unexpected_members() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (c, w) = fixture(vec![
        ("PROPFIND /base/d/", 207, xml("")),
        ("PROPFIND /base/d/", 207, xml(&format!("{SELF}<response/>"))),
        ("MKCOL /base/z/", 403, String::new()),
    ]);
    let p = Progress::default();
    c.with_files(&p, |s| {
        for _ in 0..2 {
            assert!(s.remove("d/", "", &p).is_err())
        }
        assert_eq!(
            s.mkdir("z/", &p).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        Ok(())
    })
    .unwrap();
    w.join().unwrap();
    p.cancel();
    assert_eq!(
        c.list("", &p).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    )
}

#[test]
fn file_protocols_do_not_probe_writes_and_addresses_have_no_credentials() {
    for url in ["https://localhost/dav/", "sftp://localhost/"] {
        let c = Connection::files(Location::parse(url, "", String::new()).unwrap()).unwrap();
        assert_eq!(
            c.check_permissions("").err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(c.access("child/").can_write());
        assert!(c.access("").can_delete());
    }
    let c = Connection::files(
        Location::parse("https://localhost/dav/", "alice", "secret".into()).unwrap(),
    )
    .unwrap();
    let mut item = folder(&c);
    item.key = "a #1/".into();
    assert_eq!(
        c.file_address(&item).unwrap(),
        "https://localhost/dav/a%20%231/"
    );
    assert!(resolve(c.files.as_ref().unwrap(), "../outside").is_err());
}

#[test]
fn dav_known_conflict_stops_the_whole_batch_before_mkdir() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (c, w) = fixture(vec![("PROPFIND /base/", 207, xml(SELF))]);
    let m = Meter::default();
    let plan = Plan::prepare(
        c,
        String::new(),
        vec![Change::Folder("new".into()), Change::Folder("d".into())],
        None,
        &m,
    )
    .unwrap();
    assert_eq!(
        plan.execute(&m).err().unwrap().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(m.stats().2, 0);
    w.join().unwrap();
}

#[test]
fn bare_dav_versions_are_quoted_and_changed_sources_are_retained() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (c, worker) = fixture(vec![
        (
            "PROPFIND /base/d/",
            207,
            xml(&CHILD.replace("\"v1\"", "v1")),
        ),
        ("DELETE /base/d/a.txt", 412, String::new()),
    ]);
    let row = c.list("d/", &Progress::default()).unwrap().pop().unwrap();
    assert_eq!(row.identity().1, Some("\"v1\""));
    let m = Meter::default();
    let plan = Plan::prepare(c, "d/".into(), vec![Change::Delete(row)], None, &m).unwrap();
    let failed = plan.execute(&m).unwrap().unwrap();
    assert_eq!(failed.first_error(), Some(io::ErrorKind::InvalidData));
    assert_eq!(m.stats().2, 0);
    worker.join().unwrap()
}
#[test]
fn missing_or_weak_versions_do_not_authorize_destructive_file_changes() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for raw in ["", "W/\"v1\"", "*", "foo,bar"] {
        let (c, worker) = fixture(vec![(
            "PROPFIND /base/d/",
            207,
            xml(&CHILD.replace("\"v1\"", raw)),
        )]);
        let row = c.list("d/", &Progress::default()).unwrap().pop().unwrap();
        assert!(row.downloadable());
        for change in [
            Change::Delete(row.clone()),
            Change::Rename(row, "other".into()),
        ] {
            assert!(
                Plan::prepare(
                    c.clone(),
                    "d/".into(),
                    vec![change],
                    None,
                    &Meter::default()
                )
                .is_err()
            );
        }
        worker.join().unwrap()
    }
}

#[test]
fn dav_delete_denial_does_not_disable_other_directories() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (c, w) = fixture(vec![
        ("PROPFIND /base/d/", 207, xml(CHILD)),
        ("DELETE /base/d/a.txt", 403, String::new()),
        ("MKCOL /base/other/new/", 201, String::new()),
    ]);
    let p = Progress::default();
    let row = c.list("d/", &p).unwrap().pop().unwrap();
    c.with_files(&p, |s| {
        let (key, version) = row.identity();
        assert_eq!(
            s.remove(key, version.unwrap(), &p).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        s.mkdir("other/new/", &p)
    })
    .unwrap();
    assert!(c.access("other/").can_write());
    w.join().unwrap();
}

#[test]
fn dav_upload_refusal_keeps_existing_file_and_allows_retry() {
    let _lock = super::super::tests::FIXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (c, w) = fixture(vec![
        ("PUT /base/d/a.txt", 412, String::new()),
        ("PUT /base/d/b.txt", 201, String::new()),
        ("HEAD /base/d/b.txt", 405, "no-length".into()),
        ("GET /base/d/b.txt", 200, "abc".into()),
    ]);
    let p = Progress::default();
    c.with_files(&p, |s| {
        let mut file = tempfile::tempfile()?;
        file.write_all(b"abc")?;
        use std::io::Seek;
        file.rewind()?;
        assert_eq!(
            s.put(
                Upload {
                    temp: "d/a.txt",
                    target: "d/final",
                    replace: None
                },
                file.try_clone()?,
                3,
                &p
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::AlreadyExists
        );
        file.rewind()?;
        s.put(
            Upload {
                temp: "d/b.txt",
                target: "d/final",
                replace: None,
            },
            file,
            3,
            &p,
        )
    })
    .unwrap();
    w.join().unwrap();
}

#[test]
fn dav_rejects_delete_without_a_reliable_version_before_network_io() {
    let (c, w) = fixture(vec![]);
    let p = Progress::default();
    c.with_files(&p, |s| {
        for tag in ["", "W/\"v1\"", "*", "missing:1"] {
            assert_eq!(
                s.remove("d/a.txt", tag, &p).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        Ok(())
    })
    .unwrap();
    w.join().unwrap();
}

#[derive(Default)]
struct Vault(std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>);
impl Platform for Vault {
    fn places(&self) -> Vec<xfm_platform::Place> {
        vec![]
    }
    fn open(&self, _: &Path) -> io::Result<()> {
        unreachable!()
    }
    fn is_hidden(&self, _: &Path, _: Option<&std::fs::Metadata>) -> bool {
        false
    }
    fn is_application(&self, _: &Path) -> bool {
        false
    }
    fn bucket_key(&self, id: &str) -> io::Result<Vec<u8>> {
        self.0.lock().unwrap().get(id).cloned().ok_or_else(invalid)
    }
    fn set_bucket_key(&self, id: &str, data: Option<&[u8]>) -> io::Result<()> {
        let mut store = self.0.lock().unwrap();
        if let Some(data) = data {
            store.insert(id.into(), data.to_vec());
        } else {
            store.remove(id);
        }
        Ok(())
    }
}

#[test]
fn file_logins_round_trip_without_persisting_credentials_in_profiles() {
    let vault = Vault::default();
    for (address, pass) in [
        ("https://example.org:8443/dav/中文%23/", "fixture密码"),
        ("sftp://example.org:2222/pub/", ""),
    ] {
        let loc = Location::parse(address, "test-user", pass.into()).unwrap();
        let c = Connection::named_files(loc, "Test", true).unwrap();
        let json = serde_json::to_string(c.profile()).unwrap();
        assert!(!json.contains("test-user") && !json.contains("fixture"));
        let p: BucketProfile = serde_json::from_str(&json).unwrap();
        assert!(Connection::restore(p.clone(), &vault).is_err());
        c.remember(&vault).unwrap();
        let restored = Connection::restore(p.clone(), &vault).unwrap();
        assert_eq!(restored.profile(), c.profile());
        let root = restored.files.unwrap();
        assert_eq!(root.auth.user, "test-user");
        assert_eq!(root.auth.password, pass);
        assert_eq!(root.url.as_str(), p.endpoint);
        for endpoint in [
            "https://other.example/",
            "https://example.org:8443/dav/other/",
        ] {
            let mut changed = p.clone();
            changed.endpoint = endpoint.into();
            assert!(Connection::restore(changed, &vault).is_err());
        }
        forget(&p, &vault).unwrap();
        assert!(Connection::restore(p, &vault).is_err());
    }
}

#[test]
fn saved_addresses_without_login_are_reusable_and_anonymous_connections_need_no_key() {
    let vault = Vault::default();
    let loc = Location::parse("https://example.org/dav", "user", "pass".into()).unwrap();
    let c = Connection::named_files(loc.clone(), "", false).unwrap();
    assert_eq!(c.profile().label, "example.org");
    assert!(c.remember(&vault).is_err());
    assert!(Connection::restore(c.profile().clone(), &vault).is_err());
    let again = Connection::named_files(loc, "", false)
        .unwrap()
        .reuse_file_profile(c.profile());
    assert_eq!(again.profile(), c.profile());
    let guest = Connection::named_files(
        Location::parse("https://example.org/", "", String::new()).unwrap(),
        "",
        true,
    )
    .unwrap();
    assert!(!guest.profile().remembered);
    assert!(
        Connection::restore(guest.profile().clone(), &vault)
            .unwrap()
            .is_files()
    );
    assert!(vault.0.lock().unwrap().is_empty());
}

#[cfg(windows)]
#[test]
#[ignore = "使用随机连接 ID 和虚构登录信息验证系统凭据管理器"]
fn temporary_webdav_login_roundtrip() {
    let api = xfm_platform_windows::Windows;
    let loc = Location::parse(
        "https://example.invalid/webdav/",
        "test-user",
        "fixture-password".into(),
    )
    .unwrap();
    let c = Connection::named_files(loc, "test", true).unwrap();
    let profile = c.profile().clone();
    assert!(Connection::restore(profile.clone(), &api).is_err());
    c.remember(&api).unwrap();
    let restored = Connection::restore(profile.clone(), &api);
    forget(&profile, &api).unwrap();
    assert!(Connection::restore(profile.clone(), &api).is_err());
    let restored = restored.unwrap();
    assert_eq!(restored.profile(), &profile);
    assert_eq!(restored.files.unwrap().auth.password, "fixture-password");
}

fn ssh_fixture(identity: xfm_core::SshIdentity, remember: bool) -> Connection {
    let opts = xfm_core::SshOptions {
        identity,
        host_key:
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAICQ5cck4hEsH+fJ4NGbqlZDC7oAMPcnjz9Yi33iCO7XS"
                .into(),
    };
    let loc = Location::parse(
        "sftp://example.invalid:2200/",
        "fixture-user",
        String::new(),
    )
    .unwrap()
    .with_ssh(opts, "fixture-login".into())
    .unwrap();
    Connection::named_files(loc, "test", remember).unwrap()
}

fn ssh_vault_checks(vault: &dyn Platform) {
    use xfm_core::SshIdentity::*;
    for identity in [
        Password,
        PrivateKey(std::env::temp_dir().join("test key").display().to_string()),
    ] {
        let temporary = ssh_fixture(identity.clone(), false);
        assert!(temporary.remember(vault).is_err());
        let c = ssh_fixture(identity, true);
        let mut p = c.profile().clone();
        let serialized = serde_json::to_string(&p).unwrap();
        assert!(!serialized.contains("fixture-login") && !serialized.contains("fixture-user"));
        p.label = "renamed".into();
        c.remember(vault).unwrap();
        let restored = Connection::restore(p.clone(), vault);
        let mut different = p.clone();
        different.endpoint = "sftp://example.invalid:2201/".into();
        let moved = Connection::restore(different, vault);
        let mut different = p.clone();
        different.ssh.as_mut().unwrap().host_key.push('A');
        let changed = Connection::restore(different, vault);
        let mut different = p.clone();
        different.ssh.as_mut().unwrap().identity =
            PrivateKey(std::env::temp_dir().join("other").display().to_string());
        let replaced = Connection::restore(different, vault);
        forget(&p, vault).unwrap();
        assert!(Connection::restore(p.clone(), vault).is_err());
        assert!(moved.is_err() && changed.is_err() && replaced.is_err());
        let restored = restored.unwrap();
        assert_eq!(restored.profile(), &p);
        assert_eq!(restored.files.unwrap().auth.password, "fixture-login");
    }
}
#[test]
fn sftp_secrets_bind_host_key_port_and_private_key_but_not_label() {
    ssh_vault_checks(&Vault::default());
}
#[test]
#[ignore = "使用随机连接 ID 和虚构登录信息验证 SFTP 凭据保存和遗忘"]
fn temporary_sftp_credentials() {
    #[cfg(windows)]
    ssh_vault_checks(&xfm_platform_windows::Windows);
    #[cfg(target_os = "macos")]
    ssh_vault_checks(&xfm_platform_macos::Mac);
}
