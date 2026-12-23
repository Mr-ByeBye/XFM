use super::*;
use crate::remote::object::tests::FIXTURES;

const PAGE_ONE: &str = "<ListPartsResult><Bucket>fixture</Bucket><Key>a b</Key><UploadId>a+=/</UploadId><IsTruncated>true</IsTruncated><NextPartNumberMarker>1</NextPartNumberMarker><Part><PartNumber>1</PartNumber><ETag>\"part\"</ETag><Size>4</Size></Part></ListPartsResult>";
const FOREIGN_PAGE: &str = "<ListPartsResult><Bucket>fixture</Bucket><Key>a b</Key><UploadId>unrelated</UploadId><IsTruncated>false</IsTruncated></ListPartsResult>";
const CHANGED: &str = "<ListPartsResult><Bucket>fixture</Bucket><Key>a b</Key><UploadId>a+=/</UploadId><IsTruncated>false</IsTruncated><Part><PartNumber>1</PartNumber><ETag>\"different\"</ETag><Size>4</Size></Part></ListPartsResult>";
const COMPLETED: &str = "<CompleteMultipartUploadResult><Bucket>fixture</Bucket><Key>a b</Key><ETag>\"part\"</ETag></CompleteMultipartUploadResult>";

struct Interrupted {
    dir: tempfile::TempDir,
    root: std::path::PathBuf,
    c: Connection,
    worker: thread::JoinHandle<Vec<String>>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Interrupted {
    // 通过实际上传留下一个已确认的分片, 避免测试自行拼装或绕过断点校验.
    fn new(replies: &[(u16, &'static str)]) -> Self {
        let guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("state");
        fs::write(dir.path().join("a b"), b"abcdEFgh9").unwrap();
        let mut script = vec![(200, INIT), (200, ""), (503, "")];
        script.extend_from_slice(replies);
        let (c, worker) = fixture(script);
        assert_eq!(
            transfer(&c, dir.path(), &Progress::default())
                .unwrap_err()
                .kind(),
            io::ErrorKind::ResourceBusy
        );
        Self {
            dir,
            root,
            c,
            worker,
            _guard: guard,
        }
    }

    fn check_requests(self, expected: &[&str]) {
        let requests = self.worker.join().unwrap();
        assert_eq!(requests.len(), 3 + expected.len());
        for (request, op) in requests[3..].iter().zip(expected) {
            let mut line = request.lines().next().unwrap().split_whitespace();
            let method = line.next().unwrap();
            let target = line.next().unwrap();
            match *op {
                "head" => {
                    assert_eq!(method, "head");
                    assert_eq!(target, "/fixture/a%20b");
                    assert!(!request.contains("if-match:"));
                }
                "2" | "3" => {
                    assert_eq!(method, "put");
                    assert_eq!(
                        target,
                        format!("/fixture/a%20b?partnumber={op}&uploadid=a%2b%3d%2f")
                    );
                    assert!(request.ends_with(if *op == "2" { "efgh" } else { "9" }));
                }
                "commit" => {
                    assert_eq!(method, "post");
                    assert_eq!(target, "/fixture/a%20b?uploadid=a%2b%3d%2f");
                    assert!(request.contains("if-none-match: *"));
                    assert_eq!(request.matches("<part>").count(), 3);
                }
                "abort" => {
                    assert_eq!(method, "delete");
                    // 删除必须仅针对这一笔分片, 不能退化成删除同名对象.
                    assert_eq!(target, "/fixture/a%20b?uploadid=a%2b%3d%2f");
                }
                "list" | "next" => {
                    assert_eq!(method, "get");
                    let query = target.strip_prefix("/fixture/a%20b?").unwrap();
                    assert!(query.split('&').any(|s| s == "uploadid=a%2b%3d%2f"));
                    assert_eq!(
                        query.split('&').any(|s| s == "part-number-marker=1"),
                        *op == "next"
                    );
                }
                _ => panic!("unexpected test operation {op}"),
            }
        }
    }
}

#[test]
fn abort_verifies_parts_and_requires_remote_disappearance() {
    let h = Interrupted::new(&[(200, LIST), (204, ""), (404, EXPIRED)]);
    let p = Progress::default();
    let list = pending_at(&h.c, "", &h.root, &p).unwrap();
    assert_eq!(list.items.len(), 1);
    let item = &list.items[0];
    assert_eq!(item.key, "a b");
    assert_eq!((item.size, item.confirmed, item.parts), (9, 4, 1));
    assert!(
        pending_at(&h.c, "other/", &h.root, &p)
            .unwrap()
            .items
            .is_empty()
    );
    abort_at(&h.c, item, &h.root, &p).unwrap();
    assert!(pending_at(&h.c, "", &h.root, &p).unwrap().items.is_empty());
    assert_eq!(fs::read(h.dir.path().join("a b")).unwrap(), b"abcdEFgh9");
    h.check_requests(&["list", "abort", "list"]);
}

#[test]
fn expired_upload_only_discards_its_local_checkpoint() {
    let h = Interrupted::new(&[(404, EXPIRED)]);
    let p = Progress::default();
    let unrelated = h.root.join("keep.txt");
    fs::write(&unrelated, b"untouched").unwrap();
    let list = pending_at(&h.c, "", &h.root, &p).unwrap();
    abort_at(&h.c, &list.items[0], &h.root, &p).unwrap();
    assert!(pending_at(&h.c, "", &h.root, &p).unwrap().items.is_empty());
    assert_eq!(fs::read(&unrelated).unwrap(), b"untouched");
    h.check_requests(&["list"]);
}

#[test]
fn abort_keeps_checkpoint_if_any_stage_is_denied_or_unverified() {
    for (replies, expected) in [
        (vec![(403, "")], vec!["list"]),
        (vec![(404, "")], vec!["list"]),
        (
            vec![(404, "<Error><Code>NoSuchBucket</Code></Error>")],
            vec!["list"],
        ),
        (vec![(200, PAGE_ONE), (404, EXPIRED)], vec!["list", "next"]),
        (
            vec![(200, LIST), (204, ""), (404, "")],
            vec!["list", "abort", "list"],
        ),
        (vec![(200, CHANGED)], vec!["list"]),
        (
            vec![(200, PAGE_ONE), (200, FOREIGN_PAGE)],
            vec!["list", "next"],
        ),
        (vec![(200, LIST), (403, "")], vec!["list", "abort"]),
        (vec![(200, LIST), (200, "")], vec!["list", "abort"]),
        (
            vec![(200, LIST), (204, ""), (403, "")],
            vec!["list", "abort", "list"],
        ),
        (
            vec![(200, LIST), (204, ""), (200, LIST)],
            vec!["list", "abort", "list"],
        ),
        (
            vec![(200, LIST), (204, ""), (503, "")],
            vec!["list", "abort", "list"],
        ),
    ] {
        let h = Interrupted::new(&replies);
        let p = Progress::default();
        let list = pending_at(&h.c, "", &h.root, &p).unwrap();
        let error = abort_at(&h.c, &list.items[0], &h.root, &p).unwrap_err();
        if replies.last().unwrap().0 == 403 {
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }
        let remaining = pending_at(&h.c, "", &h.root, &p).unwrap();
        assert_eq!(remaining.items.len(), 1);
        let item = &remaining.items[0];
        assert_eq!(item.key, "a b");
        assert_eq!((item.confirmed, item.parts), (4, 1));
        h.check_requests(&expected);
    }
}

#[test]
fn altered_key_disconnected_session_and_cancellation_are_rejected_locally() {
    let h = Interrupted::new(&[(404, EXPIRED)]);
    let p = Progress::default();
    let mut list = pending_at(&h.c, "", &h.root, &p).unwrap();
    let item = &mut list.items[0];
    item.key = "other".into();
    assert!(abort_at(&h.c, item, &h.root, &p).is_err());
    item.key = "a b".into();
    let offline = h.c.clone().attach(Default::default());
    assert!(!offline.connected());
    assert!(abort_at(&offline, item, &h.root, &p).is_err());
    let cancelled = Progress::default();
    cancelled.cancel();
    assert!(abort_at(&h.c, item, &h.root, &cancelled).is_err());
    // 唯一一个预设的 404 应留给本次合法操作. 任何提前联网都会使此处失败.
    assert_eq!(pending_at(&h.c, "", &h.root, &p).unwrap().items.len(), 1);
    abort_at(&h.c, item, &h.root, &p).unwrap();
    h.check_requests(&["list"]);
}

#[test]
fn resume_rejects_another_source_before_any_network_request() {
    let h = Interrupted::new(&[(404, EXPIRED)]);
    let p = Progress::default();
    let list = pending_at(&h.c, "", &h.root, &p).unwrap();
    let item = &list.items[0];
    let other = h.dir.path().join("different");
    fs::write(&other, b"abcdEFgh9").unwrap();
    assert!(resume_at(&h.c, item, &other, &h.root, &p).is_err());
    let src = h.dir.path().join("a b");
    let modified = src.metadata().unwrap().modified().unwrap();
    fs::write(&src, b"abcdEFgh0").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&src)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert!(resume_at(&h.c, item, &src, &h.root, &p).is_err());
    assert_eq!(pending_at(&h.c, "", &h.root, &p).unwrap().items.len(), 1);
    abort_at(&h.c, item, &h.root, &p).unwrap();
    h.check_requests(&["list"]);
}

#[test]
fn explicit_resume_skips_verified_part_and_accepts_commit_receipt() {
    let h = Interrupted::new(&[
        (404, ""),
        (200, LIST),
        (200, ""),
        (200, ""),
        (404, ""),
        (200, COMPLETED),
    ]);
    let p = Progress::default();
    let list = pending_at(&h.c, "", &h.root, &p).unwrap();
    let src = h.dir.path().join("a b");
    resume_at(&h.c, &list.items[0], &src, &h.root, &p).unwrap();
    assert_eq!(p.bytes(), 9);
    assert!(pending_at(&h.c, "", &h.root, &p).unwrap().items.is_empty());
    h.check_requests(&["head", "list", "2", "3", "head", "commit"]);
}

#[test]
fn explicit_resume_never_restarts_an_expired_upload() {
    let h = Interrupted::new(&[(404, ""), (404, EXPIRED), (404, EXPIRED)]);
    let p = Progress::default();
    let list = pending_at(&h.c, "", &h.root, &p).unwrap();
    let item = &list.items[0];
    let src = h.dir.path().join("a b");
    assert_eq!(
        resume_at(&h.c, item, &src, &h.root, &p).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(pending_at(&h.c, "", &h.root, &p).unwrap().items.len(), 1);
    abort_at(&h.c, item, &h.root, &p).unwrap();
    h.check_requests(&["head", "list", "list"]);
}

#[test]
fn failed_initiation_does_not_accumulate_empty_records() {
    let _guard = FIXTURES.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a b"), b"abcdEFgh9").unwrap();
    let (c, worker) = fixture(vec![(403, ""), (503, ""), (200, "<Error/>")]);
    for _ in 0..3 {
        assert!(transfer(&c, dir.path(), &Progress::default()).is_err());
        assert_eq!(fs::read_dir(dir.path().join("state")).unwrap().count(), 0);
    }
    assert_eq!(worker.join().unwrap().len(), 3);
}
