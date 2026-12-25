//! ListObjectsV2 单层枚举. 解析和校验共用一次 XML 遍历.
use super::*;
use roxmltree::Node;

fn value<'a>(node: Node<'a, '_>) -> io::Result<&'a str> {
    if node.children().any(|child| child.is_element())
        || node.children().filter(Node::is_text).count() > 1
    {
        return Err(invalid());
    }
    Ok(node.text().unwrap_or_default())
}

pub(super) fn field<'a>(node: Node<'a, '_>, name: &str) -> io::Result<Option<&'a str>> {
    let mut fields = node
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == name);
    let first = fields.next().map(value).transpose()?;
    if fields.next().is_some() {
        return Err(invalid());
    }
    Ok(first)
}

pub(super) fn valid_etag(s: &str) -> bool {
    (3..=256).contains(&s.len())
        && s.starts_with('"')
        && s.ends_with('"')
        && s.as_bytes()[1..s.len() - 1]
            .iter()
            .all(|&b| b.is_ascii_graphic() && b != b'"')
}

struct Listing<'a> {
    prefix: &'a str,
    owner: &'a str,
    rows: Vec<Object>,
    seen: HashSet<String>,
}

impl Listing<'_> {
    fn entry(&mut self, node: Node<'_, '_>, folder: bool) -> io::Result<()> {
        let key = field(node, if folder { "Prefix" } else { "Key" })?.ok_or_else(invalid)?;
        if key.len() > 1024 {
            return Err(invalid());
        }
        // S3 可能同时返回本路径的目录标记和同名普通文件. 只忽略前者.
        if !folder && !self.prefix.is_empty() && key == self.prefix {
            return Ok(());
        }
        let rest = key.strip_prefix(self.prefix).ok_or_else(invalid)?;
        let name = if folder {
            rest.strip_suffix('/').ok_or_else(invalid)?
        } else {
            rest
        };
        if !component(name) || self.rows.len() >= 100_000 || !self.seen.insert(key.to_owned()) {
            return Err(invalid());
        }
        let size = if folder {
            0
        } else {
            field(node, "Size")?
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?
        };
        let modified = field(node, "LastModified")?
            .map(|s| {
                chrono::DateTime::parse_from_rfc3339(s)
                    .map(Into::into)
                    .map_err(|_| invalid())
            })
            .transpose()?;
        let etag = field(node, "ETag")?
            .filter(|s| !folder && valid_etag(s))
            .map(str::to_owned);
        self.rows.push(Object {
            rights: Default::default(),
            key: key.into(),
            name: name.into(),
            owner: self.owner.into(),
            folder,
            size,
            modified,
            etag,
        });
        Ok(())
    }

    fn page(&mut self, xml: &[u8], progress: &Progress) -> io::Result<Option<String>> {
        let xml = std::str::from_utf8(xml).map_err(|_| invalid())?;
        let doc = roxmltree::Document::parse_with_options(
            xml,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 100000,
            },
        )
        .map_err(|_| invalid())?;
        let root = doc.root_element();
        if root.tag_name().name() != "ListBucketResult"
            || field(root, "EncodingType")?.is_some_and(|e| !e.is_empty())
            || field(root, "Prefix")?.is_some_and(|s| s != self.prefix)
            || field(root, "Delimiter")?.is_some_and(|s| s != "/")
        {
            return Err(invalid());
        }
        let more = field(root, "IsTruncated")?
            .map(|s| s.parse::<bool>().map_err(|_| invalid()))
            .transpose()?;
        let next = field(root, "NextContinuationToken")?;
        if more.is_some_and(|flag| flag != next.is_some())
            || next
                .is_some_and(|s| s.is_empty() || s.len() > 8192 || s.chars().any(char::is_control))
        {
            return Err(invalid());
        }
        let mut count = 0;
        for node in root.children().filter(Node::is_element) {
            let folder = match node.tag_name().name() {
                "CommonPrefixes" => true,
                "Contents" => false,
                _ => continue,
            };
            progress.check()?;
            count += 1;
            if count > 1000 {
                return Err(invalid());
            }
            self.entry(node, folder)?;
        }
        Ok(next.map(str::to_owned))
    }
}

pub(super) fn bucket_page(
    c: &Connection,
    xml: &[u8],
    rows: &mut Vec<Object>,
    names: &mut HashSet<String>,
    progress: &Progress,
) -> io::Result<Option<String>> {
    let doc = roxmltree::Document::parse_with_options(
        std::str::from_utf8(xml).map_err(|_| invalid())?,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100000,
        },
    )
    .map_err(|_| invalid())?;
    let root = doc.root_element();
    if !root.has_tag_name("ListAllMyBucketsResult") {
        return Err(invalid());
    }
    let mut groups = root.children().filter(|n| n.has_tag_name("Buckets"));
    let group = groups.next().ok_or_else(invalid)?;
    if groups.next().is_some() {
        return Err(invalid());
    }
    for bucket in group.children().filter(Node::is_element) {
        progress.check()?;
        let name = field(bucket, "Name")?.ok_or_else(invalid)?;
        if !bucket.has_tag_name("Bucket")
            || name.is_empty()
            || rows.len() >= 100000
            || !names.insert(name.into())
        {
            return Err(invalid());
        }
        c.at_bucket(name).map_err(|_| invalid())?;
        rows.push(Object {
            rights: Default::default(),
            name: name.into(),
            folder: true,
            size: 0,
            modified: None,
            key: format!("{name}/"),
            etag: None,
            owner: c.profile.id.clone(),
        });
    }
    let token = field(root, "ContinuationToken")?.filter(|s| !s.is_empty());
    if token.is_some_and(|t| t.len() > 8192 || t.chars().any(char::is_control)) {
        return Err(invalid());
    }
    Ok(token.map(str::to_owned))
}
impl Connection {
    /// 仅验证配置的首个目录页, 不触发写入或遍历大目录.
    pub fn validate_listing(&self) -> io::Result<()> {
        if self.is_files() {
            return self.list("", &Progress::default()).map(|_| ());
        }
        let progress = Progress::default();
        if self.is_bucket_list() {
            return run(Some(self), &progress, async {
                transport::Client::buckets(self, &progress, true)
                    .await
                    .map(|_| ())
            });
        }
        let prefix = &self.profile.prefix;
        run(Some(self), &progress, async {
            let client = transport::Client::new(self)?;
            let mut limit = super::super::LIMIT as usize;
            let xml = client
                .page(prefix, None, false, &mut limit, &progress)
                .await?;
            Listing {
                prefix,
                owner: &self.profile.id,
                rows: Vec::new(),
                seen: HashSet::new(),
            }
            .page(&xml, &progress)?;
            Ok(())
        })
    }
    pub fn list(&self, prefix: &str, progress: &Progress) -> io::Result<Vec<Object>> {
        let mut rows = self.list_progressive(prefix, progress, |_, _| {})?;
        rows.sort_unstable_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.cmp(&b.name)));
        Ok(rows)
    }
    /// 暂存第一屏和页进度, 完成后交给调用方按最终的列排序一次.
    pub fn list_progressive(
        &self,
        prefix: &str,
        progress: &Progress,
        mut preview: impl FnMut(&[Object], usize),
    ) -> io::Result<Vec<Object>> {
        if !prefix.starts_with(&self.profile.prefix) || !safe_prefix(prefix) {
            return Err(input());
        }
        progress.check()?;
        if self.is_bucket_list() {
            if !prefix.is_empty() {
                return Err(input());
            }
            return run(
                Some(self),
                progress,
                transport::Client::buckets(self, progress, false),
            );
        }
        if self.is_files() {
            return self.with_files(progress, |s| files::list(self, s, prefix, progress, None));
        }
        run(Some(self), progress, async {
            let client = transport::Client::new(self)?;
            let mut items = Listing {
                prefix,
                owner: &self.profile.id,
                rows: Vec::new(),
                seen: HashSet::new(),
            };
            let mut seen = HashSet::new();
            let mut token = None;
            let mut remaining = 32 * 1024 * 1024usize;
            let mut shown = false;
            for _ in 0..512 {
                progress.check()?;
                let mut page_limit = remaining.min(super::super::LIMIT as usize);
                let xml = client
                    .page(prefix, token.as_deref(), false, &mut page_limit, progress)
                    .await?;
                remaining = remaining.checked_sub(xml.len()).ok_or_else(invalid)?;
                token = items.page(&xml, progress)?;
                match &token {
                    None => {
                        progress.check()?;
                        return Ok(items.rows);
                    }
                    Some(next) if !seen.insert(next.clone()) => return Err(invalid()),
                    Some(_) => {
                        let n = items.rows.len();
                        let view = if shown {
                            &[][..]
                        } else {
                            &items.rows[..n.min(500)]
                        };
                        shown |= n > 0;
                        preview(view, n);
                    }
                }
            }
            Err(invalid())
        })
    }
}
