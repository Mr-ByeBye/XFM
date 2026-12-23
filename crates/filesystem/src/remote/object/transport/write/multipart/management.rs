//! 只操作本机已验证的上传会话, 不列举整个桶的上传, 不以普通对象删除作为回退.
use super::*;
use crate::remote::object::{Connection, batch::Kind, run, safe_prefix};

impl Connection {
    pub fn pending_uploads(&self, prefix: &str, p: &Progress) -> io::Result<PendingList> {
        pending_at(self, prefix, &checkpoint::root()?, p)
    }

    pub fn abort_upload(&self, item: &PendingUpload, p: &Progress) -> io::Result<()> {
        abort_at(self, item, &checkpoint::root()?, p)
    }

    pub fn resume_upload(&self, item: &PendingUpload, src: &Path, p: &Progress) -> io::Result<()> {
        resume_at(self, item, src, &checkpoint::root()?, p)
    }
}

pub(super) fn pending_at(
    c: &Connection,
    prefix: &str,
    root: &Path,
    p: &Progress,
) -> io::Result<PendingList> {
    if !safe_prefix(prefix) || !prefix.starts_with(&c.profile.prefix) {
        return Err(input());
    }
    if !c.connected() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    p.check()?;
    let list = checkpoint::pending(root, &Client::new(c)?, prefix, p)?;
    if !c.connected() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    p.check()?;
    Ok(list)
}

fn authorize(c: &Connection, item: &PendingUpload, kind: Kind) -> io::Result<()> {
    let dir = item.key.rfind('/').map_or("", |end| &item.key[..=end]);
    if !c.connected() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if item.key.len() > 1024
        || !item.key.starts_with(&c.profile.prefix)
        || !item.key.split('/').all(crate::remote::component)
        || item.size == 0
        || item.width() == 0
        || item.size.div_ceil(item.width()) > MAX_PARTS as u64
    {
        return Err(input());
    }
    c.allow(dir, kind)
}

pub(super) fn resume_at(
    c: &Connection,
    item: &PendingUpload,
    src: &Path,
    root: &Path,
    p: &Progress,
) -> io::Result<()> {
    authorize(c, item, Kind::Upload)?;
    if !src.is_absolute() {
        return Err(input());
    }
    run(Some(c), p, async {
        let client = Client::new(c)?;
        // 与批量上传一样, 拒绝重解析点, 在整个操作中持有源目录句柄.
        let mut guards = Vec::new();
        for dir in src
            .ancestors()
            .skip(1)
            .take_while(|path| path.parent().is_some())
        {
            p.check()?;
            guards.push(crate::remote::object::upload_parent_guard(dir)?);
        }
        client
            .upload_checked(src, &item.key, p, None, Some((item, root)))
            .await
    })
}

pub(super) fn abort_at(
    c: &Connection,
    item: &PendingUpload,
    root: &Path,
    p: &Progress,
) -> io::Result<()> {
    authorize(c, item, Kind::Delete)?;
    run(Some(c), p, async {
        let client = Client::new(c)?;
        let journal = checkpoint::reopen(root, &client, item)?;
        if journal.id.is_empty() || !checkpoint::matches(&journal, item) {
            return Err(invalid());
        }
        // 复用续传的分页校验, 放弃时只需要分片长度和本机回执, 不必重读源文件.
        let geometry = Parts {
            size: item.size,
            width: item.width(),
            digests: Vec::new(),
        };
        let key = &item.key;
        if client.reconcile(key, &geometry, &journal, p).await? {
            authorize(c, item, Kind::Delete)?;
            let query = format!("uploadId={}", sign::encode(&journal.id, false));
            let response = client
                .object_request(Method::DELETE, key, &query, &[], None, p)
                .await?;
            if response.status().as_u16() != 204 {
                return Err(invalid());
            }
            // 在途分片可能晚于取消到达. 结果不明确时保留断点, 供用户再次检查.
            if client.reconcile(key, &geometry, &journal, p).await? {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
        }
        p.check()?;
        journal.finish()
    })
}

impl Client<'_> {
    pub(in super::super) async fn resume_parts(
        &self,
        path: &Path,
        item: &PendingUpload,
        file: &mut tokio::fs::File,
        meta: &fs::Metadata,
        p: &Progress,
        root: &Path,
    ) -> io::Result<(String, Journal)> {
        self.send_parts(
            path,
            &item.key,
            file,
            meta,
            p,
            Layout {
                width: item.width(),
                root,
                resume: Some(item),
            },
        )
        .await?
        .ok_or_else(invalid)
    }
}
