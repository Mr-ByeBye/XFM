//! 只有本机已经确认且在服务端仍然匹配的分片可以跳过. 取消时保留断点,
//! 不枚举桶内的上传任务, 不清理其他程序的分片, 提交前检查同名对象.
use super::*;
use std::io::SeekFrom;
mod checkpoint;
use checkpoint::Journal;
pub use checkpoint::{PendingList, PendingUpload};
mod management;
#[cfg(test)]
use management::{abort_at, pending_at, resume_at};
#[cfg(test)]
mod tests;

const MIB: u64 = 1024 * 1024;
pub(super) const THRESHOLD: u64 = 64 * MIB;
const MAX_PARTS: usize = 10_000;

fn part_size(size: u64, r2: bool) -> io::Result<u64> {
    let limit = (1024 - u64::from(r2)) * MAX_SINGLE;
    if size == 0 || size > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    // R2 要求除尾片外等长. 按 MiB 向上取整, 最大对象也不会超过 10000 片.
    Ok(size.div_ceil(MAX_PARTS as u64 * MIB).max(16) * MIB)
}

struct Parts {
    size: u64,
    width: u64,
    digests: Vec<[u8; 32]>,
}

struct Layout<'a> {
    width: u64,
    root: &'a Path,
    resume: Option<&'a PendingUpload>,
}

impl Parts {
    async fn scan(
        file: &mut tokio::fs::File,
        size: u64,
        width: u64,
        p: &Progress,
    ) -> io::Result<Self> {
        let mut digests = Vec::with_capacity(size.div_ceil(width) as usize);
        let mut buf = vec![0; 256 * 1024];
        let mut left = size;
        while left > 0 {
            let mut part = left.min(width);
            left -= part;
            let mut hash = Sha256::new();
            while part > 0 {
                p.check()?;
                let n = part.min(buf.len() as u64) as usize;
                file.read_exact(&mut buf[..n]).await?;
                hash.update(&buf[..n]);
                part -= n as u64;
            }
            digests.push(hash.finalize().into());
        }
        Ok(Self {
            size,
            width,
            digests,
        })
    }

    fn length(&self, i: usize) -> u64 {
        self.width
            .min(self.size.saturating_sub(i as u64 * self.width))
    }
}

async fn xml(mut response: Response, p: &Progress) -> io::Result<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        p.check()?;
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| invalid())
}

fn parse<'a>(
    text: &'a str,
    expected: &str,
    bucket: &str,
    key: &str,
) -> io::Result<roxmltree::Document<'a>> {
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 50000,
        },
    )
    .map_err(|_| invalid())?;
    let root = doc.root_element();
    // S3 完成合并时即使返回 HTTP 200 也可能含有 Error.
    if root.tag_name().name() != expected
        || root
            .descendants()
            .any(|node| node.tag_name().name() == "Error")
        || listing::field(root, "Bucket")? != Some(bucket)
        || listing::field(root, "Key")? != Some(key)
    {
        return Err(invalid());
    }
    Ok(doc)
}

fn check_page(
    root: roxmltree::Node<'_, '_>,
    parts: &Parts,
    journal: &Journal,
    marker: usize,
) -> io::Result<Option<usize>> {
    if listing::field(root, "UploadId")? != Some(journal.id.as_str()) {
        return Err(invalid());
    }
    let mut i = marker;
    for row in root.children().filter(|n| n.tag_name().name() == "Part") {
        let number = listing::field(row, "PartNumber")?.and_then(|n| n.parse::<usize>().ok());
        let size = listing::field(row, "Size")?.and_then(|n| n.parse::<u64>().ok());
        let etag = listing::field(row, "ETag")?
            .filter(|s| listing::valid_etag(s))
            .ok_or_else(invalid)?;
        // 最多有一片请求在途. 丢失回执时该片需要重传, 绝不以服务端清单代替本机回执.
        if i as u64 >= parts.size.div_ceil(parts.width)
            || i > journal.tags.len()
            || number != Some(i + 1)
            || size != Some(parts.length(i))
            || journal.tags.get(i).is_some_and(|prior| prior != etag)
        {
            return Err(invalid());
        }
        i += 1;
    }
    match listing::field(root, "IsTruncated")? {
        Some("false") if i >= journal.tags.len() => Ok(None),
        Some("true")
            if i > marker
                && (i as u64) < parts.size.div_ceil(parts.width)
                && listing::field(root, "NextPartNumberMarker")?
                    .and_then(|v| v.parse::<usize>().ok())
                    == Some(i) =>
        {
            Ok(Some(i))
        }
        _ => Err(invalid()),
    }
}

fn completion(tags: &[String]) -> String {
    use std::fmt::Write;
    let mut text =
        String::from("<CompleteMultipartUpload xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">");
    for (i, tag) in tags.iter().enumerate() {
        let escaped = tag
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let _ = write!(
            text,
            "<Part><PartNumber>{}</PartNumber><ETag>{escaped}</ETag></Part>",
            i + 1
        );
    }
    text.push_str("</CompleteMultipartUpload>");
    text
}

impl Client<'_> {
    async fn reconcile(
        &self,
        key: &str,
        parts: &Parts,
        journal: &Journal,
        p: &Progress,
    ) -> io::Result<bool> {
        let id = sign::encode(&journal.id, false);
        let mut marker = 0;
        loop {
            let query = if marker == 0 {
                format!("max-parts=1000&uploadId={id}")
            } else {
                format!("max-parts=1000&part-number-marker={marker}&uploadId={id}")
            };
            let response = self
                .object_request(Method::GET, key, &query, &[], None, p)
                .await?;
            let missing = response.status().as_u16() == 404;
            let text = xml(response, p).await?;
            if missing {
                let doc = roxmltree::Document::parse_with_options(
                    &text,
                    roxmltree::ParsingOptions {
                        allow_dtd: false,
                        nodes_limit: 256,
                    },
                )
                .map_err(|_| invalid())?;
                let root = doc.root_element();
                if marker == 0
                    && root.tag_name().name() == "Error"
                    && listing::field(root, "Code")? == Some("NoSuchUpload")
                    && listing::field(root, "UploadId")?.is_none_or(|id| id == journal.id)
                    && listing::field(root, "Key")?.is_none_or(|value| value == key)
                    && listing::field(root, "Bucket")?
                        .is_none_or(|bucket| bucket == self.connection.profile.bucket)
                {
                    return Ok(false);
                }
                return Err(invalid());
            }
            let page = parse(
                &text,
                "ListPartsResult",
                &self.connection.profile.bucket,
                key,
            )?;
            match check_page(page.root_element(), parts, journal, marker)? {
                None => return Ok(true),
                Some(next) => marker = next,
            }
        }
    }

    async fn commit_parts(&self, key: &str, journal: &Journal, p: &Progress) -> io::Result<String> {
        let text = completion(&journal.tags);
        let hash = hex(&Sha256::digest(text.as_bytes()));
        let len = text.len() as u64;
        // B2 在提交请求签名前查询, 其他端点同时发送写入条件.
        self.preflight_create(key, p).await?;
        let query = format!("uploadId={}", sign::encode(&journal.id, false));
        let r = self
            .object_request(
                Method::POST,
                key,
                &query,
                &[("if-none-match", "*"), ("content-type", "application/xml")],
                Some((Body::from(text), len, &hash)),
                p,
            )
            .await?;
        let result = xml(r, p).await?;
        let doc = parse(
            &result,
            "CompleteMultipartUploadResult",
            &self.connection.profile.bucket,
            key,
        )?;
        listing::field(doc.root_element(), "ETag")?
            .filter(|s| listing::valid_etag(s))
            .map(str::to_owned)
            .ok_or_else(invalid)
    }

    pub(super) async fn multipart(
        &self,
        path: &Path,
        key: &str,
        file: &mut tokio::fs::File,
        meta: &fs::Metadata,
        p: &Progress,
    ) -> io::Result<Option<(String, Journal)>> {
        let width = part_size(
            meta.len(),
            self.connection.profile.r2 || self.authority.ends_with(".r2.cloudflarestorage.com"),
        )?;
        let root = checkpoint::root()?;
        self.send_parts(
            path,
            key,
            file,
            meta,
            p,
            Layout {
                width,
                root: &root,
                resume: None,
            },
        )
        .await
    }

    async fn send_parts(
        &self,
        path: &Path,
        key: &str,
        file: &mut tokio::fs::File,
        meta: &fs::Metadata,
        p: &Progress,
        layout: Layout<'_>,
    ) -> io::Result<Option<(String, Journal)>> {
        let Layout {
            width,
            root,
            resume,
        } = layout;
        let parts = Parts::scan(file, meta.len(), width, p).await?;
        let mut journal = if let Some(expected) = resume {
            let state =
                Journal::open_matching(root, self, path, key, &parts, meta.modified()?, expected)?;
            // 明确续传时, 即使云端会话已过期也不能自动创建另一份上传.
            self.absent(key, p).await?;
            state
        } else {
            Journal::open(root, self, path, key, &parts, meta.modified()?)?
        };
        if !journal.id.is_empty() {
            p.remember_upload(journal.token());
        }
        if journal.id.is_empty() || !self.reconcile(key, &parts, &journal, p).await? {
            if resume.is_some() {
                return Err(io::ErrorKind::NotFound.into());
            }
            let started = async {
                let mime = mime_guess::from_path(path).first_or_octet_stream();
                let r = self
                    .object_request(
                        Method::POST,
                        key,
                        "uploads=",
                        &[("content-type", mime.as_ref())],
                        None,
                        p,
                    )
                    .await?;
                let text = xml(r, p).await?;
                let doc = parse(
                    &text,
                    "InitiateMultipartUploadResult",
                    &self.connection.profile.bucket,
                    key,
                )?;
                journal.start(listing::field(doc.root_element(), "UploadId")?.ok_or_else(invalid)?)
            }
            .await;
            if let Err(e) = started {
                // 初始化被拒绝时及时清理空登记, 不让大量失败请求挤占列表扫描预算.
                if journal.id.is_empty() {
                    journal.finish()?;
                }
                if e.kind() == io::ErrorKind::Unsupported && meta.len() <= MAX_SINGLE {
                    return Ok(None);
                }
                return Err(e);
            }
        }
        p.remember_upload(journal.token());
        let id = sign::encode(&journal.id, false);
        p.advance((journal.tags.len() as u64 * width).min(parts.size));
        for (i, hash) in parts.digests.iter().enumerate().skip(journal.tags.len()) {
            p.check()?;
            let offset = i as u64 * width;
            let size = parts.length(i);
            file.seek(SeekFrom::Start(offset)).await?;
            let body = stream_body(file.try_clone().await?, size, offset, p);
            let query = format!("partNumber={}&uploadId={id}", i + 1);
            let response = self
                .object_request(
                    Method::PUT,
                    key,
                    &query,
                    &[],
                    Some((body, size, &hex(hash))),
                    p,
                )
                .await?;
            if p.bytes() != offset + size {
                return Err(invalid());
            }
            let tag = field(&response, header::ETAG)?
                .filter(|s| listing::valid_etag(s))
                .ok_or_else(invalid)?;
            journal.append(tag)?;
        }
        let latest = file.metadata().await?;
        if latest.len() != meta.len() || latest.modified()? != meta.modified()? {
            return Err(invalid());
        }
        let etag = self.commit_parts(key, &journal, p).await?;
        Ok(Some((etag, journal)))
    }
}
