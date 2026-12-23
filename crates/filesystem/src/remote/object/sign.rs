//! S3 请求签名. 规范路径和查询串同时用于签名与发送, 不经过表单编码.
use super::{Keys, hex};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use ring::hmac;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use zeroize::Zeroizing;

pub(super) fn encode(value: &str, path: bool) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (path && b == b'/')
        {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(DIGITS[(b >> 4) as usize]));
            out.push(char::from(DIGITS[(b & 15) as usize]));
        }
    }
    out
}

fn mac(key: &[u8], value: &str) -> Zeroizing<[u8; 32]> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let mut signature = Zeroizing::new([0u8; 32]);
    signature.copy_from_slice(hmac::sign(&key, value.as_bytes()).as_ref());
    signature
}

pub(super) struct Request<'a> {
    pub head: bool,
    pub host: &'a str,
    pub region: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    pub etag: Option<&'a str>,
    pub range: Option<&'a str>,
}

impl Request<'_> {
    pub(super) fn headers(&self, keys: &Keys, timestamp: &str) -> std::io::Result<HeaderMap> {
        self.signed(
            keys,
            timestamp,
            if self.head { "HEAD" } else { "GET" },
            None,
            &[],
        )
    }
    pub(super) fn signed(
        &self,
        keys: &Keys,
        timestamp: &str,
        method: &str,
        payload: Option<&str>,
        extra: &[(&'static str, &str)],
    ) -> std::io::Result<HeaderMap> {
        let day = &timestamp[..8];
        let region = self.region;
        let scope = format!("{day}/{region}/s3/aws4_request");
        let empty = hex(&Sha256::digest([]));
        let mut names = String::new();
        let mut canonical = Zeroizing::new(String::new());
        let mut headers = HeaderMap::new();
        let payload = payload.unwrap_or(&empty);
        let mut fields = vec![
            ("host", Some(self.host)),
            ("if-match", self.etag),
            ("range", self.range),
            ("x-amz-content-sha256", Some(payload)),
            ("x-amz-date", Some(timestamp)),
            (
                "x-amz-security-token",
                (!keys.token.is_empty()).then_some(keys.token.as_str()),
            ),
        ];
        fields.extend(extra.iter().map(|&(name, value)| (name, Some(value))));
        fields.sort_unstable_by_key(|f| f.0);
        for (name, value) in fields {
            let Some(value) = value else { continue };
            if !names.is_empty() {
                names.push(';');
            }
            names.push_str(name);
            let _ = writeln!(canonical, "{name}:{value}");
            let mut header = HeaderValue::from_str(value).map_err(|_| super::input())?;
            header.set_sensitive(name == "x-amz-security-token");
            headers.insert(name, header);
        }
        let mut hash = Sha256::new();
        for field in [method, self.path, self.query, canonical.as_str(), &names] {
            hash.update(field.as_bytes());
            hash.update(b"\n");
        }
        hash.update(payload);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{}",
            hex(&hash.finalize())
        );
        let seed = Zeroizing::new(format!("AWS4{}", keys.secret.as_str()));
        let date = mac(seed.as_bytes(), day);
        let region_key = mac(&*date, region);
        let service = mac(&*region_key, "s3");
        let signing = mac(&*service, "aws4_request");
        let signature = hex(&*mac(&*signing, &to_sign));
        let auth = Zeroizing::new(format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={signature}",
            keys.access.as_str()
        ));
        let mut header = HeaderValue::from_str(&auth).map_err(|_| super::input())?;
        header.set_sensitive(true);
        headers.insert(AUTHORIZATION, header);
        Ok(headers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aws_published_get_object_vector() {
        // AWS S3 文档的公开示例凭据和已知签名, 不连接 AWS.
        let keys = Keys {
            access: Zeroizing::new("AKIAIOSFODNN7EXAMPLE".into()),
            secret: Zeroizing::new("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into()),
            token: Zeroizing::default(),
        };
        let request = Request {
            head: false,
            host: "examplebucket.s3.amazonaws.com",
            region: "us-east-1",
            path: "/test.txt",
            query: "",
            etag: None,
            range: Some("bytes=0-9"),
        };
        let headers = request.headers(&keys, "20130524T000000Z").unwrap();
        assert!(headers[AUTHORIZATION].to_str().unwrap().ends_with(
            "Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        ));
    }
}
