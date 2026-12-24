use super::*;
use crate::remote::{LIMIT, dav};
use reqwest::{Method, RequestBuilder, Response};
use transport::network;
// 只传递方法和状态, 不把请求地址, 认证信息或服务器正文带入提示.
#[derive(Debug, Clone)]
pub(in crate::remote::object) struct DavFailure(Method, Option<u16>);
impl std::fmt::Display for DavFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WebDAV {}", self.0)?;
        if let Some(code) = self.1 {
            write!(f, " HTTP {code}")?;
        }
        Ok(())
    }
}
impl std::error::Error for DavFailure {}

fn response_error(method: Method, code: u16) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, DavFailure(method, Some(code)))
}
pub(in crate::remote::object) struct Dav<'a> {
    root: &'a Location,
    http: reqwest::Client,
    rt: Runtime,
}
fn status(code: u16, ok: &[u16]) -> io::Result<()> {
    if ok.contains(&code) {
        return Ok(());
    }
    Err(match code {
        401 | 403 | 423 => io::ErrorKind::PermissionDenied,
        404 => io::ErrorKind::NotFound,
        409 | 412 => io::ErrorKind::AlreadyExists,
        507 => io::ErrorKind::StorageFull,
        _ => io::ErrorKind::InvalidData,
    }
    .into())
}
fn conditional(req: RequestBuilder, tag: &str) -> RequestBuilder {
    if tag.is_empty() || tag.starts_with("missing:") {
        req
    } else {
        req.header("If-Match", tag)
    }
}
impl<'a> Dav<'a> {
    pub(in crate::remote::object) fn new(root: &'a Location) -> io::Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(!cfg!(test))
            .connect_timeout(Duration::from_secs(10))
            .no_gzip()
            .no_deflate()
            .no_brotli()
            .no_zstd()
            .build()
            .map_err(network)?;
        Ok(Self { root, http, rt })
    }
    fn request(&self, method: &str, key: &str) -> io::Result<RequestBuilder> {
        let mut r = self.http.request(
            Method::from_bytes(method.as_bytes()).map_err(|_| input())?,
            resolve(self.root, key)?.url,
        );
        if !self.root.auth.user.is_empty() {
            r = r.basic_auth(&self.root.auth.user, Some(&self.root.auth.password))
        }
        Ok(r)
    }
    fn send(
        &self,
        request: RequestBuilder,
        ok: &[u16],
        p: &Progress,
        mut body: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Response> {
        p.check()?;
        self.rt.block_on(async {
            let work = async {
                let request = request.build().map_err(network)?;
                let method = request.method().clone();
                let mut res = self.http.execute(request).await.map_err(|e| {
                    io::Error::new(network(e).kind(), DavFailure(method.clone(), None))
                })?;
                let code = res.status().as_u16();
                if code == 412
                    && ok.contains(&200)
                    && method != Method::PUT
                    && method.as_str() != "MOVE"
                {
                    return Err(response_error(method, code));
                }
                status(code, ok).map_err(|e| {
                    io::Error::new(e.kind(), DavFailure(method.clone(), Some(code)))
                })?;
                // 消费成功响应的短消息体, 让同批文件复用 TLS 连接
                if ok == [200] || ok == [207] {
                    while let Some(bytes) = res.chunk().await.map_err(network)? {
                        p.check()?;
                        body(&bytes).map_err(|e| {
                            io::Error::new(e.kind(), DavFailure(method.clone(), Some(code)))
                        })?;
                    }
                } else {
                    let mut left = 65536usize;
                    while let Some(b) = res.chunk().await.map_err(network)? {
                        p.check()?;
                        if b.len() >= left {
                            break;
                        }
                        left -= b.len();
                    }
                }
                Ok(res)
            };
            let stop = async {
                let mut last = p.bytes();
                let mut start = std::time::Instant::now();
                loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    p.check()?;
                    if last != p.bytes() {
                        last = p.bytes();
                        start = std::time::Instant::now();
                    } else if start.elapsed() > Duration::from_secs(30) {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
            };
            tokio::select! {r=work=>r,r=stop=>r}
        })
    }
}
impl Dav<'_> {
    pub(in crate::remote::object) fn probe(
        &mut self,
        key: &str,
        data: &[u8],
        p: &Progress,
        remaining: &mut Option<String>,
        issue: &mut Option<ProbeIssue>,
    ) -> io::Result<Access> {
        let put = self
            .request("PUT", key)?
            .header("If-None-Match", "*")
            .body(data.to_vec());
        *remaining = Some(key.to_owned());
        *issue = Some(ProbeIssue::Write);
        let response = match self.send(put, &[201, 204, 200], p, |_| Ok(())) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                *remaining = None;
                return Ok(Access::WriteDenied);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                *remaining = None;
                return Err(e);
            }
            other => other?,
        };
        let etag = |r: &Response| {
            r.headers()
                .get(reqwest::header::ETAG)
                .and_then(|h| h.to_str().ok())
                .and_then(version)
        };
        let written = etag(&response);
        *issue = Some(ProbeIssue::ReadBack);
        // 部分服务器没有 HEAD, 或列表暂时看不到点文件. 直接核对独立随机内容.
        let get = conditional(
            self.request("GET", key)?
                .header("Cache-Control", "no-cache"),
            written.as_deref().unwrap_or_default(),
        );
        let mut offset = 0;
        let read = self.send(get, &[200], p, |chunk| {
            if !data[offset..].starts_with(chunk) {
                *issue = Some(ProbeIssue::Changed);
                return Err(invalid());
            }
            offset += chunk.len();
            Ok(())
        })?;
        let observed = etag(&read);
        if offset != data.len() || matches!((&written,&observed),(Some(a),Some(b)) if a!=b) {
            *issue = Some(ProbeIssue::Changed);
            return Err(invalid());
        }
        let tag = if let Some(t) = observed.or(written) {
            t
        } else {
            // 只有 PROPFIND 返回版本时, 重新条件回读, 避免清理被替换的文件.
            *issue = Some(ProbeIssue::NoVersion);
            let (base, name) = key.split_at(key.rfind('/').map_or(0, |i| i + 1));
            let tag = self
                .list(base, p)?
                .into_iter()
                .find(|e| !e.folder && e.name == name)
                .and_then(|e| e.version.as_deref().and_then(version))
                .ok_or_else(invalid)?;
            *issue = Some(ProbeIssue::ReadBack);
            let mut check = Vec::new();
            self.get(key, &tag, data.len() as u64, &mut check, p)?;
            if check != data {
                *issue = Some(ProbeIssue::Changed);
                return Err(invalid());
            }
            tag
        };
        *issue = Some(ProbeIssue::Cleanup);
        match self.remove(key, &tag, p) {
            Ok(()) => {
                *remaining = None;
                Ok(Access::Verified)
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(Access::DeleteDenied),
            Err(e) => Err(e),
        }
    }

    fn properties(&self, key: &str, p: &Progress) -> io::Result<String> {
        let req=self.request("PROPFIND",key)?.header("Depth","1").header("Content-Type","application/xml; charset=utf-8")
 .body(r#"<propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/><getetag/></prop></propfind>"#);
        let mut xml = Vec::new();
        self.send(req, &[207], p, |b| {
            if xml.len() + b.len() > LIMIT as usize {
                return Err(invalid());
            }
            xml.extend(b);
            Ok(())
        })?;
        String::from_utf8(xml).map_err(|_| invalid())
    }
}
impl Session for Dav<'_> {
    fn list(&mut self, key: &str, p: &Progress) -> io::Result<Vec<Entry>> {
        dav::parse(&resolve(self.root, key)?.url, &self.properties(key, p)?)
    }
    fn list_for_delete(
        &mut self,
        key: &str,
        p: &Progress,
        version: &mut Option<String>,
    ) -> io::Result<Vec<Entry>> {
        let root = resolve(self.root, key)?.url;
        let xml = self.properties(key, p)?;
        let doc = dav::document(&xml)?;
        // 沿用本轮枚举的响应, 在执行整批删除之前检查每层目录.
        *version = collection_version(&root, doc.root_element(), false)?;
        dav::entries(&root, doc.root_element())
    }
    fn get(
        &mut self,
        key: &str,
        tag: &str,
        size: u64,
        out: &mut (dyn Write + Send),
        p: &Progress,
    ) -> io::Result<()> {
        let mut n = 0;
        self.send(
            conditional(self.request("GET", key)?, tag),
            &[200],
            p,
            |b| {
                n += b.len() as u64;
                if n > size {
                    return Err(invalid());
                }
                out.write_all(b)?;
                p.advance(n);
                Ok(())
            },
        )?;
        if n != size {
            return Err(invalid());
        }
        Ok(())
    }
    fn mkdir(&mut self, key: &str, p: &Progress) -> io::Result<()> {
        self.send(
            self.request("MKCOL", key)?.header("If-None-Match", "*"),
            &[201],
            p,
            |_| Ok(()),
        )?;
        Ok(())
    }
    fn rename(&mut self, key: &str, to: &str, tag: &str, p: &Progress) -> io::Result<()> {
        let req = self
            .request("MOVE", key)?
            .header("Destination", resolve(self.root, to)?.url.as_str())
            .header("Overwrite", "F");
        self.send(conditional(req, tag), &[201], p, |_| Ok(()))?;
        Ok(())
    }
    fn remove_unversioned_directory(&mut self, key: &str, p: &Progress) -> io::Result<()> {
        self.remove_directory(key, true, p)
    }
    fn remove(&mut self, key: &str, tag: &str, p: &Progress) -> io::Result<()> {
        if key.ends_with('/') {
            return self.remove_directory(key, false, p);
        }
        if !listing::valid_etag(tag) {
            return Err(invalid());
        }
        self.send(
            conditional(self.request("DELETE", key)?, tag),
            &[204, 200],
            p,
            |_| Ok(()),
        )?;
        Ok(())
    }
    fn put(&mut self, key: &str, file: File, size: u64, p: &Progress) -> io::Result<()> {
        let small = size <= 65536;
        let body = if small {
            use std::io::Read;
            let mut bytes = vec![0; size as usize];
            (&file).read_exact(&mut bytes)?;
            reqwest::Body::from(bytes)
        } else {
            transport::write::stream_body(tokio::fs::File::from_std(file), size, 0, p)
        };
        let sample = body.as_bytes().map(<[u8]>::to_vec);
        let req = self
            .request("PUT", key)?
            .header("If-None-Match", "*")
            .header("Content-Length", size)
            .body(body);
        self.send(req, &[201, 200, 204], p, |_| Ok(()))?;
        if small {
            p.advance(size);
        }
        if p.bytes() != size {
            return Err(invalid());
        }
        self.verify_upload(key, size, sample.as_deref(), p)
    }
}

impl Dav<'_> {
    fn verify_upload(
        &self,
        key: &str,
        size: u64,
        sample: Option<&[u8]>,
        p: &Progress,
    ) -> io::Result<()> {
        let head = self.send(
            self.request("HEAD", key)?
                .header("Cache-Control", "no-cache"),
            &[200, 204, 403, 404, 405, 501],
            p,
            |_| Ok(()),
        )?;
        let code = head.status().as_u16();
        // 坚果云对非空文件也可能返回 HEAD 200 和长度 0, 必须用 GET 复核.
        if code == 200
            && let Some(n) = transport::length(&head)?
            && (n != 0 || size == 0)
        {
            return if n == size {
                Ok(())
            } else {
                Err(response_error(Method::HEAD, code))
            };
        }
        // HEAD 不可用时小文件逐字节核对, 大文件仅请求首字节和总长度.
        let get = self
            .request("GET", key)?
            .header("Cache-Control", "no-cache")
            .header("Accept-Encoding", "identity");
        if let Some(expected) = sample {
            let mut remaining = expected;
            self.send(get, &[200], p, |chunk| {
                remaining = remaining.strip_prefix(chunk).ok_or_else(invalid)?;
                Ok(())
            })?;
            return if remaining.is_empty() {
                Ok(())
            } else {
                Err(response_error(Method::GET, 200))
            };
        }
        let res = self.send(get.header("Range", "bytes=0-0"), &[200, 206], p, |_| Ok(()))?;
        let code = res.status().as_u16();
        let length = if code == 206 {
            res.headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|h| h.to_str().ok())
                .and_then(|v| v.strip_prefix("bytes 0-0/"))
                .and_then(|v| v.parse::<u64>().ok())
        } else {
            transport::length(&res)?
        };
        if length != Some(size) {
            return Err(response_error(Method::GET, code));
        }
        Ok(())
    }
    fn remove_directory(&mut self, key: &str, allow_missing: bool, p: &Progress) -> io::Result<()> {
        if !key.ends_with('/') || key.trim_matches('/').is_empty() {
            return Err(invalid());
        }
        // DELETE 集合会递归删除, 不能用过滤后的空列表推断原始目录已空.
        let xml = self.properties(key, p)?;
        let fresh = collection_version(
            &resolve(self.root, key)?.url,
            dav::document(&xml)?.root_element(),
            true,
        )?;
        let tag = match fresh.as_deref() {
            Some(tag) => tag,
            None if allow_missing => "*",
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    DirectoryVersionRequired,
                ));
            }
        };
        p.check()?;
        self.send(
            conditional(self.request("DELETE", key)?, tag),
            &[204, 200],
            p,
            |_| Ok(()),
        )?;
        Ok(())
    }
}

#[derive(Debug)]
pub struct DirectoryVersionRequired;
impl std::fmt::Display for DirectoryVersionRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebDAV directory requires a strong ETag")
    }
}
impl std::error::Error for DirectoryVersionRequired {}

fn collection_version(
    root: &Url,
    multi: roxmltree::Node<'_, '_>,
    require_empty: bool,
) -> io::Result<Option<String>> {
    let missing = || io::Error::new(io::ErrorKind::Unsupported, DirectoryVersionRequired);
    let dav = |n: roxmltree::Node<'_, '_>, tag: &str| n.has_tag_name(("DAV:", tag));
    let rows = multi.children().filter(|n| n.is_element());
    if require_empty && rows.clone().nth(1).is_some() {
        return Err(io::ErrorKind::DirectoryNotEmpty.into());
    }
    let mut tag = None;
    let base = crate::remote::text(root.path())?;
    for row in rows {
        if !dav(row, "response") {
            return Err(invalid());
        }
        let mut hrefs = row.children().filter(|n| dav(*n, "href"));
        let href = hrefs.next().and_then(|n| n.text()).ok_or_else(invalid)?;
        if hrefs.next().is_some() || href.len() > 16384 || href.contains('\\') {
            return Err(invalid());
        }
        let url = root.join(href).map_err(|_| invalid())?;
        if url.origin() != root.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        if crate::remote::text(url.path())?.trim_end_matches('/') != base.trim_end_matches('/') {
            continue;
        }
        if tag.is_some() {
            return Err(missing());
        }
        let props = || {
            row.children()
                .filter(|n| {
                    dav(*n, "propstat")
                        && n.children().any(|v| {
                            dav(v, "status")
                                && v.text().and_then(|t| t.split_whitespace().nth(1)) == Some("200")
                        })
                })
                .flat_map(|n| n.children().filter(|p| dav(*p, "prop")))
                .flat_map(|n| n.children())
        };
        if !props().any(|n| dav(n, "resourcetype") && n.children().any(|c| dav(c, "collection"))) {
            return Err(invalid());
        }
        let mut versions = props().filter(|n| dav(*n, "getetag"));
        let raw = versions
            .next()
            .and_then(|n| n.text())
            .unwrap_or_default()
            .trim();
        if versions.next().is_some() {
            return Err(invalid());
        }
        tag = Some(
            if raw.is_empty() || raw.strip_prefix("W/").is_some_and(listing::valid_etag) {
                None
            } else {
                Some(version(raw).ok_or_else(invalid)?)
            },
        );
    }
    tag.ok_or_else(missing)
}
