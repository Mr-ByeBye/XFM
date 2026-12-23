//! 每个键必须收到唯一回执. 只有服务明确拒绝批量方法时才允许切回单项操作.
use super::super::{Object, hex, listing};
use super::{Client, Progress, invalid, network, sign};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fmt::Write, io};

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn results(xml: &[u8], items: &[&Object]) -> io::Result<Vec<io::Result<()>>> {
    let doc = roxmltree::Document::parse_with_options(
        std::str::from_utf8(xml).map_err(|_| invalid())?,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 30000,
        },
    )
    .map_err(|_| invalid())?;
    let root = doc.root_element();
    if root.tag_name().name() != "DeleteResult" {
        return Err(invalid());
    }
    let mut map = HashMap::new();
    for row in root.children().filter(|n| n.is_element()) {
        let key = listing::field(row, "Key")?.ok_or_else(invalid)?;
        let res = match row.tag_name().name() {
            "Deleted" => Ok(()),
            "Error" => Err(match listing::field(row, "Code")?.unwrap_or_default() {
                "AccessDenied" => io::ErrorKind::PermissionDenied.into(),
                "SlowDown" => io::ErrorKind::ResourceBusy.into(),
                "PreconditionFailed" => invalid(),
                _ => io::ErrorKind::Other.into(),
            }),
            _ => return Err(invalid()),
        };
        if map.insert(key, res).is_some() {
            return Err(invalid());
        }
    }
    if map.len() != items.len() {
        return Err(invalid());
    }
    items
        .iter()
        .map(|o| map.remove(o.key.as_str()).ok_or_else(invalid))
        .collect()
}

impl Client<'_> {
    pub(in crate::remote::object) async fn delete_many(
        &self,
        items: &[&Object],
        p: &Progress,
    ) -> io::Result<Vec<io::Result<()>>> {
        p.check()?;
        if self.connection.profile.read_only {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut xml = String::from("<Delete xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">");
        let aws = self.authority.ends_with(".amazonaws.com")
            || self.authority.ends_with(".amazonaws.com.cn");
        for o in items {
            let tag = self.connection.check_object(o)?;
            let _ = write!(xml, "<Object><Key>{}</Key>", escape(&o.key));
            if aws {
                let _ = write!(xml, "<ETag>{}</ETag>", escape(tag.trim_matches('"')));
            }
            xml.push_str("</Object>");
        }
        xml.push_str("<Quiet>false</Quiet></Delete>");
        let req = sign::Request {
            head: false,
            host: &self.authority,
            region: &self.connection.profile.region,
            path: &self.bucket_path,
            query: "delete=",
            etag: None,
            range: None,
        };
        let now = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        // S3 DeleteObjects 要求的传输校验字段, 认证仍使用 SigV4.
        let md5 = STANDARD.encode(md5::Md5::digest(xml.as_bytes()));
        let hash = hex(&Sha256::digest(xml.as_bytes()));
        let headers = req.signed(
            &self.connection.keys,
            &now,
            "POST",
            Some(&hash),
            &[("content-md5", &md5), ("content-type", "application/xml")],
        )?;
        let r = self
            .session
            .post(self.url(&req)?)
            .headers(headers)
            .body(xml)
            .send()
            .await
            .map_err(network)?;
        if matches!(r.status().as_u16(), 405 | 501) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let mut r = Self::response(r, false)?;
        let mut xml = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(network)? {
            if xml.len() + chunk.len() > 2 * 1024 * 1024 {
                return Err(invalid());
            }
            xml.extend_from_slice(&chunk);
        }
        results(&xml, items)
    }
}
