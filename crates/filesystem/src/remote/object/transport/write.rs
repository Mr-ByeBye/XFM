//! 单对象与分片条件写入. 重命名先复制并复核两端, 失败时不自动清理任何远端副本.
use super::{Client, field, length, network};
use crate::remote::object::{Object, Progress, hex, input, invalid, listing, sign};
use reqwest::{Body, Method, Response, header};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
mod multipart;
pub use multipart::{PendingList, PendingUpload};

pub(in crate::remote::object) const MAX_SINGLE: u64 = 5 * 1024 * 1024 * 1024;

pub(in crate::remote::object) fn stream_body(
    file: tokio::fs::File,
    size: u64,
    offset: u64,
    p: &Progress,
) -> Body {
    let signal = p.clone();
    Body::wrap_stream(futures_lite::stream::try_unfold(
        (file, 0u64),
        move |(mut f, done)| {
            let progress = signal.clone();
            async move {
                if done == size {
                    return Ok::<_, io::Error>(None);
                }
                progress.check()?;
                let n = (size - done).min(256 * 1024) as usize;
                let mut chunk = vec![0; n];
                f.read_exact(&mut chunk).await?;
                let total = done + n as u64;
                progress.advance(offset + total);
                Ok(Some((chunk, (f, total))))
            }
        },
    ))
}

#[derive(Clone)]
pub enum Change {
    Upload(PathBuf),
    Rename(Object, String),
    Delete(Object),
    Folder(String),
    Fetch(Object),
    Duplicate(Object),
}

impl Change {
    pub fn name(&self) -> &str {
        match self {
            Self::Upload(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
            Self::Rename(_, n) => n,
            Self::Delete(o) | Self::Fetch(o) | Self::Duplicate(o) => &o.name,
            Self::Folder(name) => name,
        }
    }
}

impl Client<'_> {
    pub(in crate::remote::object) async fn write_request(
        &self,
        method: Method,
        key: &str,
        headers: &[(&'static str, &str)],
        body: Option<(Body, u64, &str)>,
        p: &Progress,
    ) -> io::Result<Response> {
        self.object_request(method, key, "", headers, body, p).await
    }

    async fn object_request(
        &self,
        method: Method,
        key: &str,
        query: &str,
        headers: &[(&'static str, &str)],
        body: Option<(Body, u64, &str)>,
        p: &Progress,
    ) -> io::Result<Response> {
        p.check()?;
        if self.connection.profile.read_only && method != Method::HEAD {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = format!(
            "{}/{}",
            self.bucket_path.trim_end_matches('/'),
            sign::encode(key, true)
        );
        let req = sign::Request {
            head: method == Method::HEAD,
            host: &self.authority,
            region: &self.connection.profile.region,
            path: &path,
            query,
            etag: None,
            range: None,
        };
        // B2 拒绝目标条件头 (501). 发送前检查完整键, 保留复制源条件.
        // 列表和写入并非原子操作, 其他客户端仍可能在此间修改同一键.
        // 不根据错误码自动降级或重放其他端点的写请求.
        let headers = match headers {
            [("if-none-match", "*"), rest @ ..]
                if self.b2 && (method == Method::PUT || method == Method::POST) =>
            {
                self.ensure_missing_b2(key, p).await?;
                rest
            }
            _ => headers,
        };
        let now = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let signed = req.signed(
            &self.connection.keys,
            &now,
            method.as_str(),
            body.as_ref().map(|b| b.2),
            headers,
        )?;
        let streaming = body.is_some();
        let session = if streaming {
            self.upload_session()?
        } else {
            &self.session
        };
        let mut builder = session
            .request(method.clone(), self.url(&req)?)
            .headers(signed);
        if let Some((data, n, _)) = body {
            builder = builder
                .header(header::CONTENT_LENGTH, n)
                .body(data)
                .timeout(Duration::from_secs(3600));
        } else if matches!(method, Method::PUT | Method::POST) {
            builder = builder.header(header::CONTENT_LENGTH, 0);
        }
        let mut request = std::pin::pin!(builder.send());
        let resp = if streaming && method == Method::PUT {
            loop {
                let before = p.bytes();
                match tokio::time::timeout(Duration::from_secs(60), &mut request).await {
                    Ok(r) => break r.map_err(network)?,
                    Err(_) if p.bytes() == before => return Err(io::ErrorKind::TimedOut.into()),
                    Err(_) => p.check()?,
                }
            }
        } else {
            request.await.map_err(network)?
        };
        match resp.status().as_u16() {
            204 if method == Method::DELETE => Ok(resp),
            // ListParts 还需核实错误码, 不能将网关或桶的 404 当成断点过期.
            404 if method == Method::GET && query.starts_with("max-parts=") => Ok(resp),
            405 | 501 if query == "uploads=" => Err(io::ErrorKind::Unsupported.into()),
            409 | 412 if method == Method::POST => Err(io::ErrorKind::AlreadyExists.into()),
            409 | 412
                if method == Method::PUT
                    && !headers.iter().any(|(h, _)| *h == "x-amz-copy-source") =>
            {
                Err(io::ErrorKind::AlreadyExists.into())
            }
            412 => Err(invalid()),
            _ => Self::response(resp, false),
        }
    }
    // B2 按键排序, 完整键在所有同前缀键之前. 不能把 demo2 当作 demo.
    async fn exact_entry(&self, key: &str, p: &Progress) -> io::Result<Option<(String, u64)>> {
        let query = format!("list-type=2&max-keys=1&prefix={}", sign::encode(key, false));
        let mut limit = 65536;
        let xml = self.list_bytes(&query, &mut limit, p).await?;
        let mut found = None;
        crate::remote::object::batch::flat(&xml, key, |name, tag, size| {
            if name == key {
                found = Some((tag.to_owned(), size));
            }
            Ok(())
        })?;
        Ok(found)
    }
    async fn ensure_missing_b2(&self, key: &str, p: &Progress) -> io::Result<()> {
        if self.exact_entry(key, p).await?.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(())
    }
    // 小文件及目录在 B2 签名前才检查, 避免重复请求. 分片传输开始前也要避免无效上传.
    pub(in crate::remote::object) async fn preflight_create(
        &self,
        key: &str,
        p: &Progress,
    ) -> io::Result<()> {
        if self.b2 {
            Ok(())
        } else {
            self.absent(key, p).await
        }
    }
    pub(in crate::remote::object) async fn absent(
        &self,
        key: &str,
        p: &Progress,
    ) -> io::Result<()> {
        if self.b2 {
            return self.ensure_missing_b2(key, p).await;
        }
        match self.write_request(Method::HEAD, key, &[], None, p).await {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        }
    }
    pub(in crate::remote::object) async fn verify(
        &self,
        o: &Object,
        p: &Progress,
    ) -> io::Result<()> {
        if self.b2 {
            let tag = self.connection.check_object(o)?;
            return match self.exact_entry(&o.key, p).await? {
                Some((actual, n)) if actual == tag && n == o.size => Ok(()),
                None => Err(io::ErrorKind::NotFound.into()),
                _ => Err(invalid()),
            };
        }
        let head = self.object(o, true, None, p).await?;
        if length(&head)? != Some(o.size) {
            return Err(invalid());
        }
        Ok(())
    }
    pub(in crate::remote::object) async fn remove(
        &self,
        o: &Object,
        p: &Progress,
    ) -> io::Result<()> {
        // B2 无条件删除前核对列表版本, 其他服务同时发送 If-Match.
        self.verify(o, p).await?;
        self.remove_verified(o, p).await
    }
    pub(in crate::remote::object) async fn remove_verified(
        &self,
        o: &Object,
        p: &Progress,
    ) -> io::Result<()> {
        let tag = self.connection.check_object(o)?;
        let condition = [("if-match", tag)];
        let headers = if self.b2 { &[][..] } else { &condition[..] };
        let response = self
            .write_request(Method::DELETE, &o.key, headers, None, p)
            .await?;
        if response.status().as_u16() != 204 {
            return Err(invalid());
        }
        Ok(())
    }

    pub(in crate::remote::object) async fn copy(
        &self,
        o: &Object,
        key: &str,
        p: &Progress,
    ) -> io::Result<String> {
        let src = format!(
            "/{}/{}",
            self.connection.profile.bucket,
            sign::encode(&o.key, true)
        );
        let tag = self.connection.check_object(o)?;
        let guard = if self.connection.profile.r2
            || self.authority.ends_with(".r2.cloudflarestorage.com")
        {
            "cf-copy-destination-if-none-match"
        } else {
            "if-none-match"
        };
        let mut r = self
            .write_request(
                Method::PUT,
                key,
                &[
                    (guard, "*"),
                    ("x-amz-copy-source", &src),
                    ("x-amz-copy-source-if-match", tag),
                ],
                None,
                p,
            )
            .await?;
        // CopyObject 的 HTTP 200 也可能携带 Error, 必须读完回执.
        let mut data = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(network)? {
            if data.len() + chunk.len() > 65536 {
                return Err(invalid());
            }
            data.extend_from_slice(&chunk);
        }
        let doc = roxmltree::Document::parse(std::str::from_utf8(&data).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        let root = doc.root_element();
        if root.tag_name().name() != "CopyObjectResult"
            || root.descendants().any(|n| n.tag_name().name() == "Error")
        {
            return Err(invalid());
        }
        let mut tags = root.children().filter(|n| n.tag_name().name() == "ETag");
        let etag = tags
            .next()
            .and_then(|n| n.text())
            .filter(|s| listing::valid_etag(s))
            .ok_or_else(invalid)?;
        if tags.next().is_some() {
            return Err(invalid());
        }
        Ok(etag.to_owned())
    }

    pub(in crate::remote::object) async fn upload(
        &self,
        path: &Path,
        key: &str,
        p: &Progress,
        snapshot: Option<(u64, std::time::SystemTime)>,
    ) -> io::Result<()> {
        if !self.b2 || snapshot.is_some_and(|(n, _)| n >= multipart::THRESHOLD) {
            self.absent(key, p).await?;
        }
        self.upload_checked(path, key, p, snapshot, None).await
    }
    async fn upload_checked(
        &self,
        path: &Path,
        key: &str,
        p: &Progress,
        snapshot: Option<(u64, std::time::SystemTime)>,
        resume: Option<(&PendingUpload, &Path)>,
    ) -> io::Result<()> {
        let meta = path.symlink_metadata()?;
        if !path.is_absolute() || !meta.is_file() || crate::blocked(&meta) {
            return Err(input());
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1).custom_flags(0x00200000);
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(path)?;
        let actual = file.metadata()?;
        let size = actual.len();
        if snapshot.is_some_and(|(n, t)| n != size || Some(t) != actual.modified().ok())
            || !actual.is_file()
            || crate::blocked(&actual)
            || size != meta.len()
            || actual.modified()? != meta.modified()?
        {
            return Err(invalid());
        }
        let mut file = tokio::fs::File::from_std(file);
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let (_tag, checkpoint) = if let Some((item, root)) = resume {
            if size != item.size {
                return Err(invalid());
            }
            let (tag, journal) = self
                .resume_parts(path, item, &mut file, &actual, p, root)
                .await?;
            (tag, Some(journal))
        } else if size >= multipart::THRESHOLD {
            if let Some((tag, checkpoint)) =
                self.multipart(path, key, &mut file, &actual, p).await?
            {
                (tag, Some(checkpoint))
            } else {
                file.rewind().await?;
                (
                    self.put_file(file, size, key, mime.as_ref(), p).await?,
                    None,
                )
            }
        } else {
            (
                self.put_file(file, size, key, mime.as_ref(), p).await?,
                None,
            )
        };
        // 普通 PUT 已取得 ETag, 分片提交已解析完成回执. 不再依赖额外 HEAD 或回读.
        if let Some(checkpoint) = checkpoint {
            checkpoint.finish()?;
        }
        Ok(())
    }

    async fn put_file(
        &self,
        mut file: tokio::fs::File,
        size: u64,
        key: &str,
        mime: &str,
        p: &Progress,
    ) -> io::Result<String> {
        if size > MAX_SINGLE {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let mut digest = Sha256::new();
        let mut buf = vec![0; 256 * 1024];
        let mut remaining = size;
        while remaining > 0 {
            p.check()?;
            let n = remaining.min(buf.len() as u64) as usize;
            file.read_exact(&mut buf[..n]).await?;
            digest.update(&buf[..n]);
            remaining -= n as u64;
        }
        file.rewind().await?;
        let hash = hex(&digest.finalize());
        let r = self
            .write_request(
                Method::PUT,
                key,
                &[("if-none-match", "*"), ("content-type", mime)],
                Some((stream_body(file, size, 0, p), size, &hash)),
                p,
            )
            .await?;
        if p.bytes() != size {
            return Err(invalid());
        }
        let tag = field(&r, header::ETAG)?
            .filter(|s| listing::valid_etag(s))
            .ok_or_else(invalid)?;
        Ok(tag.to_owned())
    }
}
