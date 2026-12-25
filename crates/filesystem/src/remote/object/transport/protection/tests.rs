use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Instant,
};
use xfm_core::BucketProfile;

#[test]
fn required_properties_are_not_content_etags() {
    let base = Protection::default();
    for key in [
        "x-amz-meta-project",
        "cache-control",
        "content-language",
        "content-encoding",
        "content-type",
        "content-disposition",
        "expires",
        "x-amz-server-side-encryption-aws-kms-key-id",
        "x-amz-website-redirect-location",
        "x-amz-storage-class",
        "x-amz-object-lock-mode",
    ] {
        let mut headers = header::HeaderMap::new();
        headers.insert(key, header::HeaderValue::from_static("value"));
        let original = Protection::from_headers(&headers).unwrap();
        assert!(original.matches(&base).is_err(), "{key}");
        headers.append(key, header::HeaderValue::from_static("second"));
        assert!(Protection::from_headers(&headers).is_err());
    }
    let mut headers = header::HeaderMap::new();
    headers.insert("x-amz-missing-meta", header::HeaderValue::from_static("1"));
    assert!(Protection::from_headers(&headers).is_err());
}

const ACL: &str = r#"<AccessControlPolicy xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Owner><ID>owner</ID><DisplayName>old</DisplayName></Owner><AccessControlList><Grant><Grantee xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="CanonicalUser"><ID>reader</ID></Grantee><Permission>READ</Permission></Grant></AccessControlList></AccessControlPolicy>"#;
const TAG: &str = "<Tagging><TagSet><Tag><Key>x</Key><Value>A&amp;B</Value></Tag><Tag><Key>z</Key><Value/></Tag></TagSet></Tagging>";
#[test]
fn grants_and_tags_compare_semantics_and_reject_incomplete_responses() {
    let mut a = Protection::default();
    let mut b = Protection::default();
    a.load_xml(ACL.as_bytes(), true).unwrap();
    a.load_xml(TAG.as_bytes(), false).unwrap();
    b.load_xml(ACL.replace("old", "changed").as_bytes(), true)
        .unwrap();
    b.load_xml(b"<Tagging><TagSet><Tag><Value></Value><Key>z</Key></Tag><Tag><Key>x</Key><Value>A&amp;B</Value></Tag></TagSet></Tagging>",false).unwrap();
    a.matches(&b).unwrap();
    for changed in [
        ACL.replace("reader", "new"),
        ACL.replace("owner", "foreign"),
        ACL.replace("READ", "WRITE"),
    ] {
        b.load_xml(changed.as_bytes(), true).unwrap();
        assert!(a.matches(&b).is_err());
    }
    b.load_xml(ACL.as_bytes(), true).unwrap();
    b.load_xml(TAG.replace("A", "C").as_bytes(), false).unwrap();
    assert!(a.matches(&b).is_err());
    assert!(
        b.load_xml(TAG.replace("<Key>z", "<Key>x").as_bytes(), false)
            .is_err()
    );
    assert!(b.load_xml(b"<Tagging/>", false).is_err());
    assert!(
        b.load_xml(ACL.replace("<ID>reader</ID>", "").as_bytes(), true)
            .is_err()
    );
}

#[test]
fn cleanup_keeps_source_for_changed_metadata_tags_or_unreadable_aws_acl() {
    for (aws, denied) in [(false, false), (true, true), (true, false)] {
        let expected = if aws && !denied { 6 } else { 2 };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            let mut calls = Vec::new();
            let mut until = Instant::now() + Duration::from_secs(4);
            while Instant::now() < until {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                    assert!(request.len() < 16384);
                }
                calls.push(String::from_utf8(request).unwrap());
                let status = if denied && calls.len() == 2 {
                    "403 Forbidden"
                } else {
                    "200 OK"
                };
                let extra = if !aws && calls.len() == 2 {
                    "x-amz-meta-original: value\r\n"
                } else {
                    ""
                };
                let body = match calls.len() {
                    2 | 5 if aws && !denied => ACL,
                    3 => TAG,
                    6 => "<Tagging><TagSet/></Tagging>",
                    _ => "",
                };
                write!(stream,"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"v1\"\r\n{extra}\r\n{body}",body.len()).unwrap();
                if calls.len() >= expected {
                    until = Instant::now() + Duration::from_millis(150);
                }
            }
            calls
        });
        let c = Connection::new(
            BucketProfile {
                endpoint,
                bucket: "fixture".into(),
                region: "auto".into(),
                ..Default::default()
            },
            "test".into(),
            "test".into(),
            String::new(),
        )
        .unwrap();
        let item = |key: &str| Object {
            rights: Default::default(),
            name: key.into(),
            key: key.into(),
            size: 0,
            etag: Some("\"v1\"".into()),
            folder: false,
            modified: None,
            owner: c.profile.id.clone(),
        };
        let mut client = Client::new(&c).unwrap();
        // 只替换签名选用的 Host, TCP 目标保持回环地址.
        if aws {
            client.authority = "s3.amazonaws.com".into();
        }
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(client.cleanup_copy(&item("old"), &item("new"), &Progress::default()));
        assert_eq!(
            result.unwrap_err().kind(),
            if denied {
                io::ErrorKind::PermissionDenied
            } else {
                io::ErrorKind::InvalidData
            }
        );
        let calls = server.join().unwrap();
        assert_eq!(calls.len(), expected);
        assert!(!calls.iter().any(|s| s.starts_with("DELETE ")));
        if expected == 6 {
            assert!(calls[2].starts_with("GET /fixture/new?tagging= "));
            assert!(calls[5].starts_with("GET /fixture/old?tagging= "));
        }
        assert!(calls[0].starts_with("HEAD /fixture/new "));
        assert!(calls[1].starts_with(if aws {
            "GET /fixture/new?acl= "
        } else {
            "HEAD /fixture/old "
        }));
    }
}
