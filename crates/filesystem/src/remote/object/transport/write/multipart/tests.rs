use super::*;
use crate::remote::object::Connection;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Instant, SystemTime},
};
use xfm_core::BucketProfile;
mod management;

const EXPIRED: &str = "<Error><Code>NoSuchUpload</Code></Error>";
const INIT: &str = "<InitiateMultipartUploadResult><Bucket>fixture</Bucket><Key>a b</Key><UploadId>a+=/</UploadId></InitiateMultipartUploadResult>";
const LIST: &str = "<ListPartsResult><Bucket>fixture</Bucket><Key>a b</Key><UploadId>a+=/</UploadId><IsTruncated>false</IsTruncated><Part><PartNumber>1</PartNumber><ETag>\"part\"</ETag><Size>4</Size></Part></ListPartsResult>";
const DONE: &str = "<CompleteMultipartUploadResult><Bucket>fixture</Bucket><Key>a b</Key><ETag>\"result\"</ETag></CompleteMultipartUploadResult>";

fn fixture(replies: Vec<(u16, &'static str)>) -> (Connection, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let profile = BucketProfile {
        bucket: "fixture".into(),
        region: "auto".into(),
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        ..Default::default()
    };
    let c = Connection::new(
        profile,
        "public-example".into(),
        "example-only".into(),
        String::new(),
    )
    .unwrap();
    let worker = thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, body) in replies {
            let t = Instant::now();
            let mut stream = loop {
                if let Ok((s, _)) = listener.accept() {
                    break s;
                }
                if t.elapsed() > Duration::from_secs(20) {
                    return requests;
                }
                thread::sleep(Duration::from_millis(2));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut block = [0; 4096];
            while !bytes.windows(4).any(|s| s == b"\r\n\r\n") {
                let n = stream.read(&mut block).unwrap();
                if n == 0 {
                    return requests;
                }
                bytes.extend_from_slice(&block[..n]);
            }
            let start = bytes.windows(4).position(|s| s == b"\r\n\r\n").unwrap() + 4;
            let headers = String::from_utf8_lossy(&bytes[..start]).to_lowercase();
            let n = headers
                .lines()
                .find_map(|l| l.strip_prefix("content-length: ")?.parse::<usize>().ok())
                .unwrap_or_default();
            if bytes.len() < start + n {
                let prev = bytes.len();
                bytes.resize(start + n, 0);
                stream.read_exact(&mut bytes[prev..]).unwrap();
            }
            let hash = hex(&Sha256::digest(&bytes[start..]));
            assert!(headers.contains(&format!("x-amz-content-sha256: {hash}\r\n")));
            assert!(headers.contains("authorization: aws4-hmac-sha256"));
            if n > 4096 {
                bytes.truncate(start);
            }
            requests.push(String::from_utf8(bytes).unwrap().to_lowercase());
            write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\nETag: \"part\"\r\n\r\n{body}",body.len()).unwrap();
        }
        requests
    });
    (c, worker)
}

fn transfer(c: &Connection, tmp: &Path, p: &Progress) -> io::Result<String> {
    let path = tmp.join("a b");
    let root = tmp.join("state");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = Client::new(c)?;
            let mut file = tokio::fs::File::open(&path).await?;
            let meta = file.metadata().await?;
            let (tag, state) = client
                .send_parts(
                    &path,
                    "a b",
                    &mut file,
                    &meta,
                    p,
                    Layout {
                        resume: None,
                        width: 4,
                        root: &root,
                    },
                )
                .await?
                .ok_or_else(input)?;
            state.finish()?;
            Ok(tag)
        })
}

#[test]
fn resume_matches_local_receipts_and_remote_parts_across_reopen() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("a b"), b"abcdEFgh9").unwrap();
    let (c, worker) = fixture(vec![
        (200, INIT),
        (200, ""),
        (503, ""),
        (200, LIST),
        (200, ""),
        (200, ""),
        (404, ""),
        (200, DONE),
    ]);
    assert_eq!(
        transfer(&c, temp.path(), &Progress::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::ResourceBusy
    );
    let file = fs::read_dir(temp.path().join("state"))
        .unwrap()
        .find(|entry| {
            entry
                .as_ref()
                .is_ok_and(|v| v.path().extension().is_some_and(|s| s == "upload"))
        })
        .unwrap()
        .unwrap()
        .path();
    let raw = fs::read(&file).unwrap();
    for s in ["example-only", "public-example", "abcdEFgh9"] {
        assert!(!raw.windows(s.len()).any(|v| v == s.as_bytes()));
    }
    let progress = Progress::default();
    assert_eq!(transfer(&c, temp.path(), &progress).unwrap(), "\"result\"");
    assert_eq!(progress.bytes(), 9);
    assert!(!file.exists());
    let requests = worker.join().unwrap();
    assert!(requests[0].starts_with("post /fixture/a%20b?uploads= "));
    assert!(requests[1].starts_with("put /fixture/a%20b?partnumber=1&uploadid=a%2b%3d%2f "));
    assert!(requests[1].ends_with("abcd"));
    assert!(requests[3].starts_with("get /fixture/a%20b?max-parts=1000&uploadid="));
    assert!(requests[4].ends_with("efgh"));
    assert!(requests[5].ends_with("9"));
    assert!(requests[6].starts_with("head "));
    assert!(requests[7].contains("if-none-match: *"));
    assert!(requests[7].contains("signedheaders=content-type;host;if-none-match;"));
    assert_eq!(requests[7].matches("<part>").count(), 3);
    assert_eq!(
        requests
            .iter()
            .filter(|s| s.contains("?partnumber=1&"))
            .count(),
        1
    );
}

#[test]
fn complete_never_overwrites_or_accepts_embedded_errors() {
    for (code, body, kind) in [
        (
            200,
            "<Error><Code>InvalidPart</Code></Error>",
            io::ErrorKind::InvalidData,
        ),
        (412, "", io::ErrorKind::AlreadyExists),
        (409, "", io::ErrorKind::AlreadyExists),
        (
            200,
            "<CompleteMultipartUploadResult><Bucket>fixture</Bucket><Key>wrong</Key><ETag>\"result\"</ETag></CompleteMultipartUploadResult>",
            io::ErrorKind::InvalidData,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a b"), "abc").unwrap();
        let (c, worker) = fixture(vec![(200, INIT), (200, ""), (404, ""), (code, body)]);
        assert_eq!(
            transfer(&c, temp.path(), &Progress::default())
                .unwrap_err()
                .kind(),
            kind
        );
        let r = worker.join().unwrap();
        assert_eq!(r.len(), 4);
        assert!(r.last().unwrap().contains("if-none-match: *"));
    }
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("a b"), "abc").unwrap();
    let (c, worker) = fixture(vec![(200, INIT), (200, ""), (200, "")]);
    assert_eq!(
        transfer(&c, temp.path(), &Progress::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(worker.join().unwrap().last().unwrap().starts_with("head "));
}

#[test]
fn checkpoint_binds_source_destination_and_receipts() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("src");
    let (c, worker) = fixture(vec![]);
    let client = Client::new(&c).unwrap();
    let mut parts = Parts {
        size: 6,
        width: 4,
        digests: vec![[0; 32], [1; 32]],
    };
    let open = |key: &str, parts: &Parts| {
        Journal::open(
            temp.path(),
            &client,
            &src,
            key,
            parts,
            SystemTime::UNIX_EPOCH,
        )
        .unwrap()
    };
    let mut state = open("a b", &parts);
    state.start("a+=/").unwrap();
    state.append("\"part\"").unwrap();
    let page = |s: &str, journal: &Journal, parts: &Parts, marker| {
        let doc = parse(s, "ListPartsResult", "fixture", "a b")?;
        check_page(doc.root_element(), parts, journal, marker)
    };
    assert!(page(&LIST.replace("part\"", "other\""), &state, &parts, 0).is_err());
    assert!(page(&LIST.replace(">4<", ">2<"), &state, &parts, 0).is_err());
    assert!(page(&LIST.replace("a+=/", "other"), &state, &parts, 0).is_err());
    let next = LIST.replace(
        "false</IsTruncated>",
        "true</IsTruncated><NextPartNumberMarker>1</NextPartNumberMarker>",
    );
    assert_eq!(page(&next, &state, &parts, 0).unwrap(), Some(1));
    assert!(page(&next.replace("Marker>1", "Marker>0"), &state, &parts, 0).is_err());
    assert!(
        page(
            &LIST.replace("Number>1", "Number>2").replace(">4<", ">2<"),
            &state,
            &parts,
            1
        )
        .unwrap()
        .is_none()
    );
    drop(state);
    let saved = fs::read_dir(temp.path())
        .unwrap()
        .find(|entry| {
            entry
                .as_ref()
                .is_ok_and(|v| v.path().extension().is_some_and(|s| s == "upload"))
        })
        .unwrap()
        .unwrap()
        .path();
    assert!(open("another", &parts).id.is_empty());
    parts.digests[1] = [2; 32];
    assert!(open("a b", &parts).id.is_empty());
    parts.digests[1] = [1; 32];
    assert_eq!(open("a b", &parts).id, "a+=/");
    let mut altered = fs::read(&saved).unwrap();
    altered[10] ^= 1;
    fs::write(saved, altered).unwrap();
    assert!(
        Journal::open(
            temp.path(),
            &client,
            &src,
            "a b",
            &parts,
            SystemTime::UNIX_EPOCH
        )
        .is_err()
    );
    worker.join().unwrap();
}

#[test]
fn large_objects_fit_part_count_and_obey_limits() {
    for n in [THRESHOLD, MAX_SINGLE + 1, MAX_SINGLE * 1024] {
        let width = part_size(n, false).unwrap();
        assert!((5 * MIB..=MAX_SINGLE).contains(&width));
        assert!(n.div_ceil(width) <= MAX_PARTS as u64);
    }
    assert!(part_size(1023 * MAX_SINGLE, true).is_ok());
    assert!(part_size(1023 * MAX_SINGLE + 1, true).is_err());
    assert!(part_size(1024 * MAX_SINGLE + 1, false).is_err());
}

#[test]
fn expired_upload_starts_fresh_but_cancellation_never_commits() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("a b"), b"data").unwrap();
    let (c, worker) = fixture(vec![
        (200, INIT),
        (503, ""),
        (404, EXPIRED),
        (200, INIT),
        (200, ""),
        (404, ""),
        (200, DONE),
    ]);
    let stopped = Progress::default();
    stopped.cancel();
    assert_eq!(
        transfer(&c, tmp.path(), &stopped).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert_eq!(
        transfer(&c, tmp.path(), &Progress::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::ResourceBusy
    );
    assert_eq!(
        transfer(&c, tmp.path(), &Progress::default()).unwrap(),
        "\"result\""
    );
    let requests = worker.join().unwrap();
    assert!(requests[2].starts_with("get "));
    assert!(requests[3].starts_with("post /fixture/a%20b?uploads= "));
    assert!(!requests.iter().any(|s| s.starts_with("delete ")));
}

#[test]
#[ignore = "64 MiB multipart streaming probe"]
fn actual_part_sizes_and_final_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a b");
    let size = THRESHOLD + 17;
    let mut file = fs::File::create(&path).unwrap();
    let width = part_size(size, false).unwrap();
    let mut expected = Vec::new();
    for i in 0..5 {
        let bytes = vec![b'a' + i; if i == 4 { 17 } else { width as usize }];
        expected.push(hex(&Sha256::digest(&bytes)));
        file.write_all(&bytes).unwrap();
    }
    drop(file);
    let (c, worker) = fixture(vec![
        (200, INIT),
        (200, ""),
        (200, ""),
        (200, ""),
        (200, ""),
        (200, ""),
        (404, ""),
        (200, DONE),
    ]);
    let p = Progress::default();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let client = Client::new(&c).unwrap();
            let mut file = tokio::fs::File::open(&path).await.unwrap();
            let meta = file.metadata().await.unwrap();
            let (tag, state) = client
                .send_parts(
                    &path,
                    "a b",
                    &mut file,
                    &meta,
                    &p,
                    Layout {
                        resume: None,
                        width,
                        root: tmp.path(),
                    },
                )
                .await
                .unwrap()
                .unwrap();
            assert_eq!(tag, "\"result\"");
            state.finish().unwrap();
        });
    assert_eq!(p.bytes(), size);
    let requests = worker.join().unwrap();
    for (r, hash) in requests[1..6].iter().zip(expected) {
        assert!(r.contains(&format!("x-amz-content-sha256: {hash}")));
    }
    assert_eq!(requests[7].matches("<part>").count(), 5);
}
