use super::*;
use std::{io::Read, net::TcpListener, thread};

// 回环测试共享日用版的并发限额, 不能互相挤占槽位.
pub(super) static FIXTURES: Mutex<()> = Mutex::new(());

impl Connection {
    fn change(&self, prefix: &str, change: &Change, p: &Progress) -> io::Result<()> {
        let mut meter = batch::Meter::default();
        meter.signal = p.clone();
        let plan = batch::Plan::prepare(
            self.clone(),
            prefix.into(),
            vec![change.clone()],
            None,
            &meter,
        )?;
        if let Some(failed) = plan.execute(&meter)? {
            return Err(failed.first_error().unwrap_or(io::ErrorKind::Other).into());
        }
        Ok(())
    }
}

#[test]
fn account_lists_buckets_and_isolates_object_operations() {
    let _guard = FIXTURES.lock().unwrap();
    let buckets = |name: &str, next: &str| {
        format!(
            r#"<ListAllMyBucketsResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Buckets><Bucket><Name>{name}</Name></Bucket></Buckets><ContinuationToken>{next}</ContinuationToken></ListAllMyBucketsResult>"#
        )
    };
    let (mut c, server) = fixture(vec![
        (200, buckets("one", "a+b=")),
        (200, buckets("two", "")),
        (200, page("")),
        (403, String::new()),
    ]);
    Arc::make_mut(&mut c.profile).bucket.clear();
    let p = Progress::default();
    assert_eq!(c.access(""), Access::ReadOnly);
    assert!(transport::Client::new(&c).is_err());
    let rows = c.list("", &p).unwrap();
    assert_eq!(rows.len(), 2);
    let child = c.at_bucket(&rows[0].name).unwrap();
    assert_eq!(child.login_profile(), c.profile());
    assert_ne!(child.profile.id, c.at_bucket("two").unwrap().profile.id);
    assert!(child.list("", &p).unwrap().is_empty());
    assert_eq!(
        child
            .at_bucket("")
            .unwrap()
            .list("", &p)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("get / http"));
    assert!(requests[1].starts_with("get /?continuation-token=a%2bb%3d "));
    assert!(requests[2].starts_with("get /one?"));
    assert!(
        requests
            .iter()
            .all(|r| r.contains("authorization: aws4-hmac-sha256"))
    );
    assert!(c.at_bucket("../other").is_err());
    assert!(c.at_bucket(" bad").is_err());
    assert!(c.at_bucket("one").unwrap().at_bucket("two").is_ok());
}
#[test]
fn account_profiles_and_unsafe_bucket_pages() {
    for endpoint in [
        "https://s3.us-west-000.backblazeb2.com",
        "https://s3.us-east-1.amazonaws.com",
        "https://minio.example.org",
        "abcdefabcde123456789012345678901",
    ] {
        let mut p = setup(endpoint);
        p.r2 = account(endpoint);
        p.bucket = "  ".into();
        p.prefix = "docs".into();
        assert!(profile(p.clone()).is_err());
        p.prefix.clear();
        let c = Connection::new(p, "test".into(), "test".into(), String::new()).unwrap();
        assert!(c.is_bucket_list());
        assert!(!c.profile.label.is_empty());
        assert_eq!(profile((*c.profile).clone()).unwrap(), *c.profile);
        assert_eq!(
            c.at_bucket("Example-Photos").is_ok(),
            endpoint.ends_with("backblazeb2.com")
        );
        let child = c.at_bucket("images").unwrap();
        assert!(Arc::ptr_eq(&child.keys, &c.keys));
        assert!(!Arc::ptr_eq(&child.permissions, &c.permissions));
        assert!(Arc::ptr_eq(&child.session, &c.session));
        for xml in [
            "<Error/>",
            "<ListAllMyBucketsResult><Buckets><Bucket><Name>../bad</Name></Bucket></Buckets></ListAllMyBucketsResult>",
        ] {
            assert!(
                listing::bucket_page(
                    &c,
                    xml.as_bytes(),
                    &mut vec![],
                    &mut HashSet::new(),
                    &Progress::default()
                )
                .is_err()
            );
        }
    }
}
fn setup(endpoint: &str) -> BucketProfile {
    BucketProfile {
        bucket: "xfm-fixture".into(),
        region: "auto".into(),
        endpoint: endpoint.into(),
        ..Default::default()
    }
}

#[test]
fn b2_preserves_mixed_case_only_in_path_style() {
    let mut p = setup("https://s3.us-west-000.backblazeb2.com");
    p.region = "us-west-000".into();
    p.bucket = "Example-Photos".into();
    let saved = profile(p.clone()).unwrap();
    assert_eq!(saved.bucket, "Example-Photos");
    assert_eq!(profile(saved.clone()).unwrap(), saved);
    p.virtual_host = true;
    assert!(profile(p.clone()).is_err());
    p.virtual_host = false;
    for name in ["short", "Demo/Photos", "Demo..Photos", "Demo%20Photos"] {
        assert!(
            profile(BucketProfile {
                bucket: name.into(),
                ..p.clone()
            })
            .is_err()
        );
    }
    for endpoint in [
        "https://s3.us-east-1.amazonaws.com",
        "https://s3.us-west-000.backblazeb2.com.example.org",
        "https://example.org",
    ] {
        assert!(
            profile(BucketProfile {
                endpoint: endpoint.into(),
                ..p.clone()
            })
            .is_err()
        );
    }
}

#[test]
fn endpoint_and_key_scopes_are_strict() {
    let account = "abcdefabcde123456789012345678901";
    let mut p = setup(account);
    p.r2 = true;
    p.prefix = "docs".into();
    let p = profile(p).unwrap();
    assert_eq!(
        p.endpoint,
        format!("https://{account}.r2.cloudflarestorage.com")
    );
    assert_eq!(p.prefix, "docs/");
    for region in ["eu", "us", "fedramp"] {
        assert!(
            profile(BucketProfile {
                endpoint: format!("https://{account}.{region}.r2.cloudflarestorage.com/"),
                ..p.clone()
            })
            .is_ok()
        );
    }
    for suffix in [
        "/bad",
        "?token=x",
        "@example.com",
        ".example.org",
        "#test",
        ":444",
    ] {
        assert!(
            profile(BucketProfile {
                endpoint: format!("{}{suffix}", p.endpoint),
                ..p.clone()
            })
            .is_err()
        );
    }
    for path in ["/a/", "a/../", "a/./", "a//b", r"a\b"] {
        assert!(
            profile(BucketProfile {
                prefix: path.into(),
                ..p.clone()
            })
            .is_err()
        );
    }
    assert_ne!(
        target(&p),
        target(&BucketProfile {
            bucket: "other".into(),
            ..p.clone()
        })
    );
    assert!(
        Connection::new(
            BucketProfile {
                remembered: true,
                ..p
            },
            "id".into(),
            "test".into(),
            "temp".into()
        )
        .is_err()
    );
}

fn fixture(responses: Vec<(u16, String)>) -> (Connection, thread::JoinHandle<Vec<String>>) {
    fixture_range(responses, "1-3/6", "version1")
}

fn fixture_range(
    responses: Vec<(u16, String)>,
    span: &'static str,
    range_tag: &'static str,
) -> (Connection, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let handle = thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, body) in responses {
            let start = std::time::Instant::now();
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                if start.elapsed() > Duration::from_secs(5) {
                    return requests;
                }
                thread::sleep(Duration::from_millis(4));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buf = vec![];
            let mut block = [0; 4096];
            while !buf.windows(4).any(|s| s == b"\r\n\r\n") {
                let n = stream.read(&mut block).unwrap();
                if n == 0 {
                    return requests;
                }
                buf.extend_from_slice(&block[..n]);
            }
            let end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let len = String::from_utf8_lossy(&buf[..end])
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse::<usize>()
                        .ok()
                })
                .unwrap_or(0);
            if buf.len() < end + len {
                let first = buf.len();
                buf.resize(end + len, 0);
                stream.read_exact(&mut buf[first..]).unwrap();
            }
            requests.push(String::from_utf8(buf).unwrap().to_lowercase());
            if status == 408 {
                thread::sleep(Duration::from_secs(1));
            }
            let tag = if status == 206 { range_tag } else { "version1" };
            let extra = if status == 206 {
                format!("Content-Range: bytes {span}\r\n")
            } else {
                String::new()
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status} Test\r\n{extra}Content-Length: {}\r\nLocation: /other\r\nConnection: close\r\nETag: \"{tag}\"\r\n\r\n{body}",
                body.len()
            );
        }
        requests
    });
    (
        Connection::new(
            setup(&endpoint),
            "xfm-test".into(),
            "not-a-secret".into(),
            "temporary".into(),
        )
        .unwrap(),
        handle,
    )
}

fn page(content: &str) -> String {
    format!(
        r#"<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><IsTruncated>false</IsTruncated>{content}</ListBucketResult>"#
    )
}
fn object(key: &str) -> String {
    format!(
        "<Contents><Key>{key}</Key><ETag>&quot;version1&quot;</ETag><Size>6</Size><LastModified>2024-01-01T00:00:00Z</LastModified></Contents>"
    )
}

#[test]
fn progressive_pages_keep_exact_remote_keys_and_revocation_stops_plans() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let first = page(&object("z:local?.txt")).replace(
        "false</IsTruncated>",
        "true</IsTruncated><NextContinuationToken>page2</NextContinuationToken>",
    );
    let (c, server) = fixture(vec![(200, first), (200, page(&object("a ")))]);
    let token = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let c = c.attach(token.clone());
    let mut calls = 0;
    let rows = c
        .list_progressive("", &Progress::default(), |sample, n| {
            calls += 1;
            assert_eq!((sample.len(), n), (1, 1));
            assert_eq!(sample[0].name, "z:local?.txt");
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(rows[1].name, "a ");
    assert!(rows.iter().all(Object::downloadable));
    #[cfg(windows)]
    assert!(rows.iter().all(Object::requires_mapping));
    let dir = tempfile::tempdir().unwrap();
    let m = batch::Meter::default();
    let plan = batch::Plan::prepare(
        c.clone(),
        String::new(),
        rows.into_iter().map(Change::Fetch).collect(),
        Some(dir.path().into()),
        &m,
    )
    .unwrap();
    #[cfg(windows)]
    assert_eq!(plan.mapped_count(), 2);
    token.store(false, std::sync::atomic::Ordering::Release);
    assert!(!plan.connection().connected());
    assert!(plan.execute(&m).is_err());
    assert_eq!(
        c.validate_listing().unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    assert_eq!(server.join().unwrap().len(), 2);
}

#[test]
fn invalid_second_page_cannot_promote_a_partial_list() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let first = page(&object("one")).replace(
        "false</IsTruncated>",
        "true</IsTruncated><NextContinuationToken>next</NextContinuationToken>",
    );
    let (c, server) = fixture(vec![
        (200, first.clone()),
        (200, first),
        (200, page(&object("one"))),
    ]);
    c.validate_listing().unwrap();
    let mut count = 0;
    assert!(
        c.list_progressive("", &Progress::default(), |_, n| count = n)
            .is_err()
    );
    assert_eq!(count, 1);
    assert_eq!(server.join().unwrap().len(), 3);
}

#[test]
fn signed_pagination_version_and_no_overwrite() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let first = page("<CommonPrefixes><Prefix>same/</Prefix></CommonPrefixes>").replace(
        "false</IsTruncated>",
        "true</IsTruncated><NextContinuationToken>a+b=</NextContinuationToken>",
    );
    let second = page(&(object("same") + &object("中文 #+%.txt")));
    let (c, server) = fixture(vec![(200, first), (200, second), (200, "abcdef".into())]);
    let rows = c.list("", &Progress::default()).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].prefix(), Some("same/"));
    assert_eq!(rows[1].name, "same");
    let d = tempfile::tempdir().unwrap();
    let file = &rows[2];
    c.download(file, d.path(), &Progress::default()).unwrap();
    assert_eq!(
        c.download(file, d.path(), &Progress::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        std::fs::read(d.path().join("中文 #+%.txt")).unwrap(),
        b"abcdef"
    );
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 3);
    for req in &requests {
        assert!(req.starts_with("get /xfm-fixture"));
        assert!(req.contains("authorization: aws4-hmac-sha256 credential=xfm-test/"));
        assert!(req.contains("x-amz-security-token: temporary"));
    }
    assert!(requests[1].contains("continuation-token=a%2bb%3d"));
    assert!(requests[2].contains("if-match: \"version1\""));
}

#[test]
fn bad_lists_or_interrupted_downloads_never_commit() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let xml = page(&object("dir/a.txt"));
    let (c, server) = fixture(vec![
        (200, xml),
        (200, "abc".into()),
        (412, String::new()),
        (404, String::new()),
        (302, String::new()),
        (403, String::new()),
        (200, page(&object("dir/../x"))),
        (200, page(&" ".repeat(8 * 1024 * 1024))),
    ]);
    let rows = c.list("dir/", &Progress::default()).unwrap();
    let d = tempfile::tempdir().unwrap();
    let cancelled = Progress::default();
    cancelled.cancel();
    assert!(c.download(&rows[0], d.path(), &cancelled).is_err());
    for _ in 0..2 {
        assert!(
            c.download(&rows[0], d.path(), &Progress::default())
                .is_err()
        );
    }
    for kind in [
        io::ErrorKind::NotFound,
        io::ErrorKind::InvalidData,
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::InvalidData,
        io::ErrorKind::InvalidData,
    ] {
        assert_eq!(
            c.list("dir/", &Progress::default()).unwrap_err().kind(),
            kind
        );
    }
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    assert_eq!(server.join().unwrap().len(), 8);
}

#[test]
fn cancellation_drops_a_stalled_request() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![(408, String::new())]);
    let p = Progress::default();
    let signal = p.clone();
    let job = thread::spawn(move || c.list("", &p));
    thread::sleep(Duration::from_millis(180));
    signal.cancel();
    assert_eq!(
        job.join().unwrap().unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    server.join().unwrap();
}

#[test]
fn empty_object_still_needs_a_successful_conditional_get() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let xml = page(&object("dir/empty.txt").replace("<Size>6", "<Size>0"));
    let (c, server) = fixture(vec![(200, xml), (412, String::new()), (200, String::new())]);
    let d = tempfile::tempdir().unwrap();
    let file = c.list("dir/", &Progress::default()).unwrap().pop().unwrap();
    let path = d.path().join("empty.txt");
    assert!(c.download(&file, d.path(), &Progress::default()).is_err());
    assert!(!path.exists());
    c.download(&file, d.path(), &Progress::default()).unwrap();
    assert_eq!(path.metadata().unwrap().len(), 0);
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].contains("if-match: \"version1\""));
}

#[test]
fn reject_incomplete_and_looping_pagination() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let truncated = page("").replace("false", "true");
    let looping =
        page("<NextContinuationToken>again</NextContinuationToken>").replace("false", "true");
    let (c, server) = fixture(vec![
        (200, truncated),
        (200, looping.clone()),
        (200, looping),
    ]);
    for _ in 0..2 {
        assert_eq!(
            c.list("", &Progress::default()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    assert_eq!(server.join().unwrap().len(), 3);
}

const POLICY: cache::Policy = cache::Policy { mib: 64, days: 7 };

#[test]
fn cache_reuses_download_guards_edits_and_survives_restart() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![
        (200, page(&object("中文.txt"))),
        (200, "abcdef".into()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let db = cache::Cache::new(dir.path().to_owned()).unwrap();
    let p = Progress::default();
    let o = c.list("", &p).unwrap().pop().unwrap();
    assert!(o.modified.is_some());
    let copy = db.get(&c, &o, POLICY, &p).unwrap();
    assert!(!copy.hit);
    assert_eq!(db.clean(POLICY, true).unwrap(), 6);
    let file = copy.file.path.clone();
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        let f = File::open(&file).unwrap();
        let mut attr = [0u8; 96];
        // 描述符及缓冲区均由本测试持有, fgetxattr 同步写入指定长度.
        let n = unsafe {
            libc::fgetxattr(
                f.as_raw_fd(),
                c"com.apple.quarantine".as_ptr(),
                attr.as_mut_ptr().cast(),
                attr.len(),
                0,
                0,
            )
        };
        assert!(n > 0 && attr[..n as usize].ends_with(b";XFM;"));
        assert_eq!(file.parent().unwrap().read_dir().unwrap().count(), 1);
    }
    drop(copy);
    drop(db);
    let db = cache::Cache::new(dir.path().to_owned()).unwrap();
    assert!(db.get(&c, &o, POLICY, &Progress::default()).unwrap().hit);
    std::fs::write(&file, "edited").unwrap();
    assert!(db.get(&c, &o, POLICY, &Progress::default()).is_err());
    assert_eq!(db.clean(POLICY, true).unwrap(), 6);
    assert_eq!(std::fs::read(&file).unwrap(), b"edited");
    assert_eq!(server.join().unwrap().len(), 2);
}
#[test]
fn expired_cache_is_refetched_even_without_a_cleanup_pass() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![
        (200, page(&object("photo.png"))),
        (200, "abcdef".into()),
        (200, "abcdef".into()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let db = cache::Cache::new(dir.path().to_owned()).unwrap();
    let p = Progress::default();
    let o = c.list("", &p).unwrap().pop().unwrap();
    let path = db.get(&c, &o, POLICY, &p).unwrap().file.path;
    drop(db);
    #[cfg(target_os = "macos")]
    let folder = File::open(path.parent().unwrap()).unwrap();
    #[cfg(windows)]
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES};
    #[cfg(windows)]
    let folder = OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path.parent().unwrap())
        .unwrap();
    folder
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(86400 * 9))
        .unwrap();
    drop(folder);
    let db = cache::Cache::new(dir.path().to_owned()).unwrap();
    assert!(!db.get(&c, &o, POLICY, &Progress::default()).unwrap().hit);
    assert_eq!(server.join().unwrap().len(), 3);
}

#[test]
fn cache_version_and_scope_are_isolated_and_eviction_is_selective() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![
        (200, page(&object("foo.jpg"))),
        (200, "abcdef".into()),
        (412, String::new()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let db = cache::Cache::new(dir.path().to_owned()).unwrap();
    let p = Progress::default();
    let mut o = c.list("", &p).unwrap().pop().unwrap();
    let file = db.get(&c, &o, POLICY, &p).unwrap().file.path;
    let other = Connection::new(
        setup(&c.profile.endpoint),
        "id".into(),
        "secret".into(),
        "".into(),
    )
    .unwrap();
    assert!(db.get(&other, &o, POLICY, &p).is_err());
    o.etag = Some("\"changed\"".into());
    assert!(db.get(&c, &o, POLICY, &Progress::default()).is_err());
    let untouched = dir.path().join("foreign.txt");
    std::fs::write(&untouched, "keep").unwrap();
    assert_eq!(db.clean(POLICY, true).unwrap(), 0);
    assert!(untouched.exists() && !file.exists());
    assert_eq!(server.join().unwrap().len(), 3);
}

#[test]
#[ignore = "仅用于 Windows Release 构建参数对照, 只使用回环服务器和临时目录"]
fn object_release_comparison() {
    let batch = page(
        &(0..500)
            .map(|i| object(&format!("照片-{i:04}.jpg")))
            .collect::<String>(),
    );
    let size = 16 * 1024 * 1024;
    let (c, server) = fixture(
        vec![(200, batch); 12]
            .into_iter()
            .chain([
                (
                    200,
                    page(&object("payload.txt").replace("<Size>6", &format!("<Size>{size}"))),
                ),
                (200, "a".repeat(size)),
            ])
            .collect(),
    );
    let start = std::time::Instant::now();
    for _ in 0..12 {
        assert_eq!(c.list("", &Progress::default()).unwrap().len(), 500);
    }
    let listing = start.elapsed().as_micros();
    let dir = tempfile::tempdir().unwrap();
    let o = c.list("", &Progress::default()).unwrap().pop().unwrap();
    let start = std::time::Instant::now();
    c.download(&o, dir.path(), &Progress::default()).unwrap();
    let elapsed = start.elapsed().as_micros();
    assert_eq!(server.join().unwrap().len(), 14);
    println!("object_bench_us {listing} {elapsed}");
}

#[test]
fn range_and_head_validate_the_exact_object_version() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (connection, server) = fixture(vec![
        (200, page(&object("子 目录/a%+b #.png"))),
        (200, "abcdef".into()),
        (206, "bcd".into()),
        (206, "bcd".into()),
        (200, "abcdef".into()),
        (200, "abcdef".into()),
    ]);
    let item = connection
        .list("子 目录/", &Progress::default())
        .unwrap()
        .pop()
        .unwrap();
    connection
        .check_version(&item, &Progress::default())
        .unwrap();
    let progress = Progress::default();
    assert_eq!(
        connection.read_range(&item, 1..4, &progress).unwrap(),
        b"bcd"
    );
    assert_eq!(progress.bytes(), 3);
    // 声明的范围不同或服务器忽略 Range 均不能按片段使用.
    for range in [2..5, 1..4, 1..7, 0..0] {
        assert!(
            connection
                .read_range(&item, range, &Progress::default())
                .is_err()
        )
    }
    let dir = tempfile::tempdir().unwrap();
    connection
        .download(&item, dir.path(), &Progress::default())
        .unwrap();
    let req = server.join().unwrap();
    assert_eq!(req.len(), 6);
    assert!(req[0].starts_with("get /xfm-fixture?delimiter=%2f&list-type=2&max-keys=500&prefix=%e5%ad%90%20%e7%9b%ae%e5%bd%95%2f http/"));
    assert!(
        req[1].starts_with(
            "head /xfm-fixture/%e5%ad%90%20%e7%9b%ae%e5%bd%95/a%25%2bb%20%23.png http/"
        )
    );
    assert!(req[2].contains("range: bytes=1-3\r\n") && req[2].contains("signedheaders=host;if-match;range;x-amz-content-sha256;x-amz-date;x-amz-security-token"));
    assert!(
        req[5].starts_with(
            "get /xfm-fixture/%e5%ad%90%20%e7%9b%ae%e5%bd%95/a%25%2bb%20%23.png http/"
        )
    );
}

#[test]
fn malformed_objects_and_inconsistent_prefixes_are_rejected() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let pages = [
        page(&(object("dir/same") + &object("dir/same"))),
        page(&object("other/item")),
        page(&object("dir/a/b")),
        page(&object("dir/foo").replace("</Key>", "</Key><Key>dir/bar</Key>")),
        page(&object("dir/bad").replace("<Size>6", "<Size>-2")),
        page(&object("dir/bad").replace("<Size>6</Size>", "")),
        page("<Delimiter>:</Delimiter>"),
        page("<Prefix>other/</Prefix>"),
        page("<EncodingType>url</EncodingType>"),
        page("<CommonPrefixes><Prefix>dir/missing-slash</Prefix></CommonPrefixes>"),
        page("<IsTruncated>false</IsTruncated>"),
        "<!DOCTYPE r [<!ENTITY x 'hi'>]><ListBucketResult/>".into(),
    ];
    let n = pages.len();
    let (c, server) = fixture(pages.into_iter().map(|body| (200, body)).collect());
    for _ in 0..n {
        assert_eq!(
            c.list("dir/", &Progress::default()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    assert_eq!(server.join().unwrap().len(), n);
}

#[test]
fn mismatched_etag_and_rate_limits_are_not_successes() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![
        (
            200,
            page(&object("asset.txt").replace("version1", "new-version")),
        ),
        (200, "abcdef".into()),
        (429, String::new()),
        (503, String::new()),
    ]);
    let item = c.list("", &Progress::default()).unwrap().pop().unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        c.download(&item, dir.path(), &Progress::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    for _ in 0..2 {
        assert_eq!(
            c.list("", &Progress::default()).unwrap_err().kind(),
            io::ErrorKind::ResourceBusy
        );
    }
    assert_eq!(server.join().unwrap().len(), 4);
}

#[test]
fn cancellation_during_body_read_releases_the_partial_copy() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let c = Connection::new(
        setup(&format!("http://{}", listener.local_addr().unwrap())),
        "xfm-test".into(),
        "not-a-secret".into(),
        String::new(),
    )
    .unwrap();
    let item = Object {
        rights: Default::default(),
        name: "body.bin".into(),
        folder: false,
        size: 16 * 1024 * 1024,
        modified: None,
        key: "body.bin".into(),
        etag: Some("\"version1\"".into()),
        owner: c.profile.id.clone(),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let progress = Progress::default();
    let job = progress.clone();
    let task = thread::spawn(move || c.download(&item, &path, &job));
    listener.set_nonblocking(true).unwrap();
    let start = std::time::Instant::now();
    let mut stream = loop {
        if let Ok((stream, _)) = listener.accept() {
            break stream;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut headers = [0u8; 4096];
    assert!(stream.read(&mut headers).unwrap() > 0);
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: 16777216\r\nConnection: close\r\nETag: \"version1\"\r\n\r\n").unwrap();
    stream.write_all(&vec![42u8; 256 * 1024]).unwrap();
    while progress.bytes() == 0 && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(5))
    }
    assert!(progress.bytes() > 0);
    progress.cancel();
    let deadline = std::time::Instant::now();
    while !task.is_finished() && deadline.elapsed() < Duration::from_secs(2) {
        thread::sleep(Duration::from_millis(10))
    }
    assert!(task.is_finished());
    assert_eq!(
        task.join().unwrap().unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn b2_uses_exact_list_and_omits_unsupported_conditions() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let path = tempfile::tempdir().unwrap();
    let src = path.path().join("demo");
    std::fs::write(&src, b"abcdef").unwrap();
    let (c, worker) = fixture(vec![
        (200, page(&object("demo2"))),
        (200, String::new()),
        (200, page(&object("demo"))),
        (204, String::new()),
        (200, page(&object("demo"))),
    ]);
    let p = Progress::default();
    run(Some(&c), &p, async {
        let mut client = transport::Client::new(&c)?;
        client.b2 = true;
        client.upload(&src, "demo", &p, None).await?;
        let item = Object {
            rights: Default::default(),
            owner: c.profile.id.clone(),
            folder: false,
            name: "demo".into(),
            key: "demo".into(),
            etag: Some("\"version1\"".into()),
            size: 6,
            modified: None,
        };
        client.remove(&item, &p).await?;
        assert_eq!(
            client.absent("demo", &p).await.unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        Ok(())
    })
    .unwrap();
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 5);
    assert!(calls[0].starts_with("get ") && calls[0].contains("prefix=demo"));
    assert!(calls[1].starts_with("put ") && calls[1].ends_with("abcdef"));
    assert!(calls[3].starts_with("delete "));
    assert!(calls.iter().all(|s| !s.starts_with("head ")
        && !s.contains("if-none-match")
        && !s.contains("if-match")));
}

#[test]
fn b2_changed_object_and_failed_listing_stop_before_mutation() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, worker) = fixture(vec![
        (200, page(&object("demo"))),
        (403, String::new()),
        (200, page(&object("demo"))),
    ]);
    let p = Progress::default();
    run(Some(&c), &p, async {
        let mut client = transport::Client::new(&c)?;
        client.b2 = true;
        let item = Object {
            rights: Default::default(),
            owner: c.profile.id.clone(),
            folder: false,
            name: "demo".into(),
            key: "demo".into(),
            etag: Some("\"old\"".into()),
            size: 6,
            modified: None,
        };
        assert_eq!(
            client.remove(&item, &p).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        for expected in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::AlreadyExists,
        ] {
            let err = client
                .write_request(
                    reqwest::Method::PUT,
                    "demo",
                    &[("if-none-match", "*")],
                    None,
                    &p,
                )
                .await
                .unwrap_err();
            assert_eq!(err.kind(), expected);
        }
        Ok(())
    })
    .unwrap();
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls.iter().all(|s| s.starts_with("get ")));
}

#[test]
fn s3_folder_create_uses_conditional_put_and_never_retries_without_guard() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    for status in [200, 501, 412] {
        let (c, worker) = fixture(vec![
            (200, page("")),
            (404, String::new()),
            (status, String::new()),
        ]);
        let result = c.change("", &Change::Folder("new dir".into()), &Progress::default());
        assert_eq!(result.is_ok(), status == 200);
        let calls = worker.join().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(
            calls[2].starts_with("put /xfm-fixture/new%20dir/ ")
                && calls[2].contains("if-none-match: *")
        );
    }
}

#[test]
fn upload_accepts_put_receipt_without_an_extra_head() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("头像.png");
    std::fs::write(&path, b"abcdef").unwrap();
    let change = Change::Upload(path);
    for r2 in [true, false] {
        let (mut c, server) = fixture(vec![(404, String::new()), (200, String::new())]);
        Arc::make_mut(&mut c.profile).r2 = r2;
        c.change("dir/", &change, &Progress::default()).unwrap();
        let calls = server.join().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].starts_with("put ") && calls[1].contains("if-none-match: *"));
    }
    let (c, server) = fixture(vec![(403, String::new())]);
    assert_eq!(
        c.change("dir/", &change, &Progress::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn signed_upload_streams_and_rejects_existing_key() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a b.txt");
    std::fs::write(&path, b"abcdef").unwrap();
    let change = Change::Upload(path);
    let (c, server) = fixture(vec![
        (404, "".into()),
        (200, "".into()),
        (200, "abcdef".into()),
    ]);
    c.change("dir/", &change, &Progress::default()).unwrap();
    assert_eq!(
        c.change("dir/", &change, &Progress::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    let calls = server.join().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls[1].starts_with("put /xfm-fixture/dir/a%20b.txt "));
    assert!(
        calls[1].contains("if-none-match: *")
            && calls[1].contains("content-type: text/plain")
            && calls[1].ends_with("abcdef")
    );
    assert!(calls[1].contains(&hex(&Sha256::digest(b"abcdef"))));
}

#[test]
fn copy_checks_both_objects_before_delete_and_stops_on_embedded_error() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let reply = "<CopyObjectResult><ETag>&quot;version1&quot;</ETag></CopyObjectResult>";
    for (body, code, count) in [
        ("<Error><Code>AccessDenied</Code></Error>", 200, 4),
        (reply, 412, 5),
        (reply, 200, 8),
    ] {
        let mut replies = vec![
            (200, page(&object("a b.txt"))),
            (404, "".into()),
            (200, "abcdef".into()),
            (200, body.into()),
            (code, "abcdef".into()),
            (200, "abcdef".into()),
            (200, "abcdef".into()),
            (204, "".into()),
        ];
        replies.truncate(count);
        let (c, server) = fixture(replies);
        let item = c.list("", &Progress::default()).unwrap().pop().unwrap();
        let result = c.change(
            "",
            &Change::Rename(item, "new.txt".into()),
            &Progress::default(),
        );
        let calls = server.join().unwrap();
        assert_eq!(result.is_ok(), count == 8);
        assert_eq!(calls.len(), count);
        assert!(calls[3].contains("x-amz-copy-source: /xfm-fixture/a%20b.txt"));
        assert!(
            calls[3].contains("x-amz-copy-source-if-match: \"version1\"")
                && calls[3].contains("if-none-match: *")
        );
        assert_eq!(calls.iter().any(|s| s.starts_with("delete ")), count == 8);
        if count == 8 {
            assert!(calls[7].contains("if-match: \"version1\""));
        }
    }
}

#[test]
fn changes_reject_stale_misplaced_cancelled_or_unsafe_items() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![(200, page(&object("a.txt"))), (412, "".into())]);
    let item = c.list("", &Progress::default()).unwrap().pop().unwrap();
    for name in ["../other", "x/y", "a.txt", ""] {
        assert!(
            c.change(
                "",
                &Change::Rename(item.clone(), name.into()),
                &Progress::default()
            )
            .is_err()
        );
    }
    let remove = Change::Delete(item);
    assert!(c.change("other/", &remove, &Progress::default()).is_err());
    let p = Progress::default();
    p.cancel();
    assert!(c.change("", &remove, &p).is_err());
    assert!(c.change("", &remove, &Progress::default()).is_err());
    assert_eq!(server.join().unwrap().len(), 2);
}

fn folder(c: &Connection) -> Object {
    Object {
        rights: Default::default(),
        name: "src".into(),
        folder: true,
        key: "src/".into(),
        size: 0,
        etag: None,
        modified: None,
        owner: c.profile.id.clone(),
    }
}

#[test]
fn recursive_plan_paginates_and_retries_only_explicit_failures() {
    use batch::{Meter, Plan};
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let first = page(&object("src/a&amp;b")).replace(
        "false</IsTruncated>",
        "true</IsTruncated><NextContinuationToken>a+b=</NextContinuationToken>",
    );
    let reply = "<DeleteResult><Error><Key>src/sub/b</Key><Code>AccessDenied</Code></Error><Deleted><Key>src/a&amp;b</Key></Deleted></DeleteResult>";
    let (c, server) = fixture(vec![
        (200, first),
        (200, page(&object("src/sub/b"))),
        (200, "abcdef".into()),
        (200, "abcdef".into()),
        (200, reply.into()),
        (200, "abcdef".into()),
        (204, String::new()),
    ]);
    let plan = Plan::prepare(
        c.clone(),
        "".into(),
        vec![Change::Delete(folder(&c))],
        None,
        &Meter::default(),
    )
    .unwrap();
    assert_eq!((plan.count(), plan.size()), (2, 12));
    let mut failed = plan.execute(&Meter::default()).unwrap().unwrap();
    assert_eq!(failed.count(), 1);
    assert!(failed.sample()[0].contains("src/sub/b"));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("failed.txt");
    failed.write_list(&out).unwrap();
    assert!(
        std::fs::read_to_string(out)
            .unwrap()
            .contains("src/sub/b\tpermission denied")
    );
    assert!(failed.execute(&Meter::default()).unwrap().is_none());
    let r = server.join().unwrap();
    assert_eq!(r.len(), 7);
    assert!(!r[0].contains("delimiter=") && r[1].contains("continuation-token=a%2bb%3d"));
    assert!(
        r[4].starts_with("post /xfm-fixture?delete=")
            && r[4].contains("content-md5: ")
            && r[4].contains("src/a&amp;b")
    );
    assert!(r[6].starts_with("delete /xfm-fixture/src/sub/b "));
}
#[test]
fn recursive_download_creates_empty_folders_but_never_escapes() {
    use batch::{Meter, Plan};
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let (c, server) = fixture(vec![
        (
            200,
            page(&(object("src/empty/").replace("<Size>6", "<Size>0") + &object("src/sub/a"))),
        ),
        (200, "abcdef".into()),
        (200, page(&object("src/../escape"))),
        (200, page(&object("src2/x"))),
    ]);
    let make = || {
        Plan::prepare(
            c.clone(),
            String::new(),
            vec![Change::Fetch(folder(&c))],
            Some(tmp.path().into()),
            &Meter::default(),
        )
    };
    assert!(
        make()
            .unwrap()
            .execute(&Meter::default())
            .unwrap()
            .is_none()
    );
    assert!(tmp.path().join("src/empty").is_dir());
    assert_eq!(
        std::fs::read(tmp.path().join("src/sub/a")).unwrap(),
        b"abcdef"
    );
    assert!(make().is_err());
    assert!(make().is_err());
    assert_eq!(server.join().unwrap().len(), 4);
}
#[test]
fn folder_rename_failure_never_starts_source_removal() {
    use batch::{Meter, Plan};
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![
        (200, page("")),
        (200, page(&object("src/a"))),
        (404, "".into()),
        (200, "abcdef".into()),
        (200, "<Error/>".into()),
    ]);
    let p = Plan::prepare(
        c.clone(),
        "".into(),
        vec![Change::Rename(folder(&c), "new".into())],
        None,
        &Meter::default(),
    )
    .unwrap();
    assert_eq!(p.execute(&Meter::default()).unwrap().unwrap().count(), 1);
    let calls = server.join().unwrap();
    assert_eq!(calls.len(), 5);
    assert!(!calls.iter().any(|s| s.starts_with("delete ")));
}
#[test]
fn upload_selection_over_128_preserves_empty_and_cancellation() {
    use batch::{Meter, Plan};
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("目录");
    std::fs::create_dir_all(dir.join("sub/empty")).unwrap();
    for i in 0..500 {
        std::fs::write(dir.join(format!("sub/{i}.txt")), b"abcd").unwrap();
    }
    let (c, server) = fixture(vec![]);
    let plan = Plan::prepare(
        c,
        "".into(),
        vec![Change::Upload(dir)],
        None,
        &Meter::default(),
    )
    .unwrap();
    assert_eq!(
        (plan.count(), plan.size(), plan.sample().len()),
        (501, 2000, 64)
    );
    let m = Meter::default();
    m.signal.cancel();
    assert!(plan.execute(&m).is_err());
    assert!(server.join().unwrap().is_empty());
}
#[test]
#[ignore = "large synthetic manifest memory probe"]
fn hundred_thousand_keys() {
    use batch::{Meter, Plan};
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![]);
    let path = tempfile::tempdir().unwrap();
    let out = path.path().join("list");
    let mut plan = Plan::probe(c, 100_000).unwrap();
    assert_eq!(plan.count(), 100000);
    plan.write_list(&out).unwrap();
    assert!(out.metadata().unwrap().len() > 1_000_000);
    assert!(server.join().unwrap().is_empty());
    drop(Meter::default());
}

#[test]
fn large_group_rechecks_a_page_excludes_changed_and_new_keys() {
    use batch::{Meter, Plan};
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let contents = (0..256)
        .map(|i| object(&format!("src/{i:03}")))
        .collect::<String>();
    let window = contents.replace(&object("src/000"), "").replace(
        &object("src/012"),
        &object("src/012").replace("version1", "later"),
    ) + &object("src/new");
    let reply = format!(
        "<DeleteResult>{}</DeleteResult>",
        (0..256)
            .filter(|i| *i != 12)
            .map(|i| format!("<Deleted><Key>src/{i:03}</Key></Deleted>"))
            .collect::<String>()
    );
    let (c, server) = fixture(vec![
        (200, page(&contents)),
        (200, page(&window)),
        (200, "abcdef".into()),
        (200, reply),
    ]);
    let plan = Plan::prepare(
        c.clone(),
        "".into(),
        vec![Change::Delete(folder(&c))],
        None,
        &Meter::default(),
    )
    .unwrap();
    let failed = plan.execute(&Meter::default()).unwrap().unwrap();
    assert_eq!(failed.count(), 1);
    assert!(failed.sample()[0].contains("src/012"));
    let calls = server.join().unwrap();
    assert_eq!(calls.len(), 4);
    assert!(calls[1].contains("start-after=src%2f000"));
    assert!(
        calls[3].starts_with("post ")
            && !calls[3].contains("src/012")
            && !calls[3].contains("src/new")
    );
    assert_eq!(calls[3].matches("<object>").count(), 255);
}

#[test]
fn same_bucket_copy_never_deletes_and_rejects_descendant_targets() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![
        (200, page(&object("a.txt"))),
        (404, String::new()),
        (200, "abcdef".into()),
        (
            200,
            "<CopyObjectResult><ETag>&quot;version1&quot;</ETag></CopyObjectResult>".into(),
        ),
        (200, "abcdef".into()),
    ]);
    let src = c.list("", &Progress::default()).unwrap().pop().unwrap();
    assert!(
        c.change(
            "src/sub/",
            &Change::Duplicate(folder(&c)),
            &Progress::default()
        )
        .is_err()
    );
    c.change("dest/", &Change::Duplicate(src), &Progress::default())
        .unwrap();
    let calls = server.join().unwrap();
    assert_eq!(calls.len(), 5);
    assert!(calls[3].starts_with("put /xfm-fixture/dest/a.txt "));
    assert!(
        !calls
            .iter()
            .any(|s| s.starts_with("delete ") || s.starts_with("post "))
    );
}

#[test]
fn parent_delete_blocks_known_restricted_child_before_mutating() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (c, server) = fixture(vec![
        (404, String::new()),
        (403, String::new()),
        (200, page(&(object("src/a") + &object("src/locked/b")))),
    ]);
    c.check_permissions("src/locked/").unwrap();
    assert!(c.access_info("src/locked/").1.is_some());
    let error = batch::Plan::prepare(
        c.clone(),
        String::new(),
        vec![Change::Delete(folder(&c))],
        None,
        &batch::Meter::default(),
    )
    .err()
    .unwrap();
    assert_eq!(batch::Plan::blocked_keys(&error).unwrap(), ["src/locked/b"]);
    let requests = server.join().unwrap();
    assert!(requests.iter().all(|r| !r.starts_with("delete ")));
}

#[test]
fn checks_are_explicit_prefix_scoped_and_fail_closed_on_denial() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let (mut c, server) = fixture(vec![
        (200, page("")),
        (404, String::new()),
        (403, String::new()),
    ]);
    c.list("", &Progress::default()).unwrap();
    assert_eq!(c.access(""), Access::Unknown);
    let report = c.check_permissions("a/").unwrap();
    assert_eq!(report.access, Access::WriteDenied);
    assert!(report.remaining_key.is_none());
    assert!(!c.clone().access("a/sub/").can_delete());
    assert!(c.access("ab/").can_write());
    assert!(c.allow("a/", batch::Kind::Download).is_ok());
    assert!(c.allow("a/", batch::Kind::Rename).is_err());
    let calls = server.join().unwrap();
    assert!(calls[0].starts_with("get "));
    assert!(calls[1].starts_with("head /xfm-fixture/a/.xfm-check-"));
    assert!(calls[2].contains("if-none-match: *"));
    Arc::make_mut(&mut c.profile).read_only = true;
    assert!(c.check_permissions("").is_err());
    assert!(c.allow("", batch::Kind::Folder).is_err());
    assert!(c.allow("", batch::Kind::Delete).is_err());
    assert!(c.allow("", batch::Kind::Cleanup).is_err());
    assert!(!c.access("").can_write());
}

#[test]
fn probe_only_cleans_its_verified_object_and_reports_leftovers() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    for (size, status, state) in [
        (32, 204, Access::Verified),
        (32, 403, Access::DeleteDenied),
        (31, 0, Access::Unknown),
    ] {
        let mut replies = vec![
            (404, String::new()),
            (200, String::new()),
            (200, "x".repeat(size)),
        ];
        if status != 0 {
            replies.push((status, String::new()));
        }
        let (c, server) = fixture(replies);
        let result = c.check_permissions("").unwrap();
        assert_eq!(result.access, state);
        assert_eq!(result.remaining_key.is_some(), status != 204);
        let req = server.join().unwrap();
        assert_eq!(req.len(), if status == 0 { 3 } else { 4 });
        let key = req[0].split_whitespace().nth(1).unwrap();
        for r in &req {
            assert_eq!(r.split_whitespace().nth(1), Some(key));
        }
        if status != 0 {
            assert!(req[3].starts_with("delete ") && req[3].contains("if-match: \"version1\""));
            assert_eq!(c.access("").can_delete(), status == 204);
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_upload_only_allows_verified_system_aliases() {
    let temp = tempfile::tempdir().unwrap();
    let link = temp.path().join("var");
    std::os::unix::fs::symlink("/private/var", &link).unwrap();
    assert!(upload_parent_guard(&link).is_err());
    for alias in ["/tmp", "/var"] {
        assert!(upload_parent_guard(Path::new(alias)).is_ok());
    }
}
