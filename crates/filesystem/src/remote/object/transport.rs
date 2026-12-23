//! S3. 只从校验后的连接配置构造目标, 不接受服务端提供的 URL.
use super::{Connection, Duration, HashSet, Object, Progress, input, invalid, listing, sign};
use reqwest::{Response, header};
use std::io;
use url::{Position, Url};
mod delete;
mod protection;
pub(super) mod write;

pub(super) struct Client<'a> {
    connection: &'a Connection,
    session: reqwest::Client,
    writes: std::sync::OnceLock<Result<reqwest::Client, io::ErrorKind>>,
    origin: String,
    authority: String,
    bucket_path: String,
    pub(super) b2: bool,
}

impl<'a> Client<'a> {
    fn http() -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(Duration::from_secs(10))
            .https_only(!cfg!(test))
    }

    // reqwest 在等待响应头时也计 read_timeout. 上传慢时只按实际发送停滞计时.
    fn upload_session(&self) -> io::Result<&reqwest::Client> {
        self.writes
            .get_or_init(|| Self::http().build().map_err(|e| network(e).kind()))
            .as_ref()
            .map_err(|e| (*e).into())
    }

    pub(super) fn new(c: &'a Connection) -> io::Result<Self> {
        if c.is_bucket_list() {
            return Err(input());
        }
        Self::build(c)
    }
    fn build(c: &'a Connection) -> io::Result<Self> {
        if c.is_files() {
            return Err(input());
        }
        let p = c.profile();
        let mut endpoint = Url::parse(&p.endpoint).map_err(|_| input())?;
        let b2 = endpoint.host_str().is_some_and(super::b2_host);
        let bucket_path = if p.virtual_host && !p.bucket.is_empty() {
            if endpoint.domain().is_none() {
                return Err(input());
            }
            let host = format!("{}.{}", p.bucket, endpoint.host_str().ok_or_else(input)?);
            endpoint.set_host(Some(&host)).map_err(|_| input())?;
            "/".into()
        } else {
            format!("/{}", p.bucket)
        };
        let authority = endpoint[Position::BeforeHost..Position::AfterPort].to_owned();
        let session = Self::http()
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(network)?;
        Ok(Self {
            connection: c,
            session,
            writes: Default::default(),
            authority,
            b2,
            bucket_path,
            origin: endpoint.origin().ascii_serialization(),
        })
    }
    async fn send(&self, request: sign::Request<'_>, progress: &Progress) -> io::Result<Response> {
        progress.check()?;
        let now = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let headers = request.headers(&self.connection.keys, &now)?;
        let url = self.url(&request)?;
        let method = if request.head {
            reqwest::Method::HEAD
        } else {
            reqwest::Method::GET
        };
        let response = self
            .session
            .request(method, url)
            .headers(headers)
            .send()
            .await
            .map_err(network)?;
        Self::response(response, request.range.is_some())
    }
    pub(super) fn url(&self, request: &sign::Request<'_>) -> io::Result<Url> {
        let mut target = format!("{}{}", self.origin, request.path);
        if !request.query.is_empty() {
            target.push('?');
            target.push_str(request.query)
        }
        if !self.connection.connected() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let url = Url::parse(&target).map_err(|_| input())?;
        if url.as_str() != target || url.origin().ascii_serialization() != self.origin {
            return Err(input());
        }
        Ok(url)
    }
    pub(super) fn response(response: Response, range: bool) -> io::Result<Response> {
        match response.status().as_u16() {
            200 if !range => Ok(response),
            206 if range => Ok(response),
            401 | 403 => Err(io::ErrorKind::PermissionDenied.into()),
            404 => Err(io::ErrorKind::NotFound.into()),
            408 | 504 => Err(io::ErrorKind::TimedOut.into()),
            429 | 503 => Err(io::ErrorKind::ResourceBusy.into()),
            500 | 502 => Err(io::ErrorKind::ConnectionAborted.into()),
            _ => Err(invalid()),
        }
    }

    pub(super) async fn page(
        &self,
        prefix: &str,
        token: Option<&str>,
        flat: bool,
        remaining: &mut usize,
        progress: &Progress,
    ) -> io::Result<Vec<u8>> {
        self.list_bytes(&list_query(prefix, token, flat), remaining, progress)
            .await
    }
    pub(super) async fn after(
        &self,
        prefix: &str,
        first: &str,
        p: &Progress,
    ) -> io::Result<Vec<u8>> {
        let mut query = list_query(prefix, None, true);
        query.push_str("&start-after=");
        query.push_str(&sign::encode(first, false));
        let mut limit = 4 * 1024 * 1024;
        self.list_bytes(&query, &mut limit, p).await
    }
    async fn list_bytes(
        &self,
        query: &str,
        remaining: &mut usize,
        progress: &Progress,
    ) -> io::Result<Vec<u8>> {
        self.xml_bytes(&self.bucket_path, query, remaining, progress)
            .await
    }
    pub(super) async fn buckets(
        c: &'a Connection,
        progress: &Progress,
        first_only: bool,
    ) -> io::Result<Vec<Object>> {
        if !c.is_bucket_list() {
            return Err(input());
        }
        let client = Self::build(c)?;
        let mut remaining = 32 * 1024 * 1024usize;
        // AWS 大配额账户要求分页, 兼容端点默认使用无参数请求.
        let aws = client.authority.ends_with(".amazonaws.com")
            || client.authority.ends_with(".amazonaws.com.cn");
        let mut query = if aws {
            "max-buckets=1000".to_owned()
        } else {
            String::new()
        };
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        let mut names = HashSet::new();
        for _ in 0..512 {
            let mut limit = remaining.min(super::super::LIMIT as usize);
            let xml = client.xml_bytes("/", &query, &mut limit, progress).await?;
            remaining = remaining.checked_sub(xml.len()).ok_or_else(invalid)?;
            let token = listing::bucket_page(c, &xml, &mut rows, &mut names, progress)?;
            let Some(next) = token else { return Ok(rows) };
            if first_only {
                return Ok(rows);
            }
            if !seen.insert(next.clone()) {
                return Err(invalid());
            }
            query = format!("continuation-token={}", sign::encode(&next, false));
            if aws {
                query.push_str("&max-buckets=1000");
            }
        }
        Err(invalid())
    }
    async fn xml_bytes(
        &self,
        path: &str,
        query: &str,
        remaining: &mut usize,
        progress: &Progress,
    ) -> io::Result<Vec<u8>> {
        let mut response = self
            .send(
                sign::Request {
                    head: false,
                    host: &self.authority,
                    region: &self.connection.profile.region,
                    path,
                    query,
                    etag: None,
                    range: None,
                },
                progress,
            )
            .await?;
        let length = length(&response)?;
        if length.is_some_and(|n| n > *remaining as u64) {
            return Err(invalid());
        }
        let mut xml = Vec::with_capacity(length.unwrap_or(0) as usize);
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            progress.check()?;
            *remaining = remaining.checked_sub(chunk.len()).ok_or_else(invalid)?;
            xml.extend_from_slice(&chunk);
        }
        if length.is_some_and(|n| n != xml.len() as u64) {
            return Err(invalid());
        }
        Ok(xml)
    }

    pub(super) async fn object(
        &self,
        item: &Object,
        head: bool,
        range: Option<std::ops::Range<u64>>,
        progress: &Progress,
    ) -> io::Result<Response> {
        let etag = self.connection.check_object(item)?;
        let path = format!(
            "{}/{}",
            self.bucket_path.trim_end_matches('/'),
            sign::encode(&item.key, true)
        );
        let (expected, span) = match range {
            Some(r) if !head && r.start < r.end && r.end <= item.size => {
                (r.end - r.start, Some(format!("{}-{}", r.start, r.end - 1)))
            }
            Some(_) => return Err(input()),
            None => (item.size, None),
        };
        let range = span.as_ref().map(|s| format!("bytes={s}"));
        let response = self
            .send(
                sign::Request {
                    head,
                    host: &self.authority,
                    region: &self.connection.profile.region,
                    path: &path,
                    query: "",
                    etag: Some(etag),
                    range: range.as_deref(),
                },
                progress,
            )
            .await?;
        // HEAD 调用方各自核实长度.
        if field(&response, header::ETAG)? != Some(etag)
            || (!head && length(&response)?.is_some_and(|n| n != expected))
        {
            return Err(invalid());
        }
        if let Some(span) = span
            && field(&response, header::CONTENT_RANGE)?
                != Some(format!("bytes {span}/{}", item.size).as_str())
        {
            return Err(invalid());
        }
        Ok(response)
    }
}

fn list_query(prefix: &str, token: Option<&str>, flat: bool) -> String {
    // 参数名严格按字节升序排列. 分页标记是不可解释的原始值, 其中的 + 和 % 也必须转义.
    let mut query = String::new();
    if let Some(token) = token {
        query.push_str("continuation-token=");
        query.push_str(&sign::encode(token, false));
        query.push('&');
    }
    if !flat {
        query.push_str("delimiter=%2F&");
    }
    query.push_str("list-type=2&max-keys=500&prefix=");
    query.push_str(&sign::encode(prefix, false));
    query
}

fn field(response: &Response, name: header::HeaderName) -> io::Result<Option<&str>> {
    let mut fields = response.headers().get_all(name).iter();
    let first = fields
        .next()
        .map(|v| v.to_str().map_err(|_| invalid()))
        .transpose()?;
    if fields.next().is_some() {
        return Err(invalid());
    }
    Ok(first)
}
pub(super) fn length(response: &Response) -> io::Result<Option<u64>> {
    field(response, header::CONTENT_LENGTH)?
        .map(|s| s.parse().map_err(|_| invalid()))
        .transpose()
}
pub(super) fn network(e: reqwest::Error) -> io::Error {
    // 不传播含对象路径及查询参数的第三方诊断.
    if e.is_timeout() {
        io::ErrorKind::TimedOut
    } else {
        io::ErrorKind::ConnectionAborted
    }
    .into()
}
