use super::*;
use crate::remote::object::listing::{field, valid_etag};

pub(super) fn name(s: &str) -> bool {
    component(s) && s.trim() == s && crate::validate_component(s.as_ref()).is_ok()
}
pub(super) fn checked_key(key: &str) -> io::Result<()> {
    if key.len() > 1024
        || !key
            .strip_suffix('/')
            .unwrap_or(key)
            .split('/')
            .all(component)
    {
        return Err(input());
    }
    Ok(())
}

pub(super) fn kind(c: &Change) -> Kind {
    match c {
        Change::Upload(_) => Kind::Upload,
        Change::Delete(_) => Kind::Delete,
        Change::Fetch(_) => Kind::Download,
        Change::Folder(_) => Kind::Folder,
        Change::Rename(..) => Kind::Rename,
        Change::Duplicate(_) => Kind::Duplicate,
    }
}
impl Plan {
    pub fn prepare_save_as(
        connection: Connection,
        prefix: String,
        o: Object,
        path: PathBuf,
        m: &Meter,
    ) -> io::Result<Self> {
        m.signal.check()?;
        let target = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(input)?;
        if !path.is_absolute()
            || !path
                .as_os_str()
                .as_encoded_bytes()
                .ends_with(target.as_bytes())
            || !download::valid_source(target)
            || download::requires_mapping(target)
            || !safe_prefix(&prefix)
            || !prefix.starts_with(&connection.profile.prefix)
            || !o.downloadable()
            || o.key.strip_prefix(&prefix) != Some(o.name.as_str())
        {
            return Err(input());
        }
        connection.allow(&prefix, Kind::Download)?;
        checked_key(&o.key)?;
        connection.check_object(&o)?;
        let mut plan = Self {
            connection,
            prefix,
            directory: Some(path.parent().ok_or_else(input)?.canonicalize()?),
            verified: None,
            sheet: Sheet::new()?,
            kind: Kind::Download,
        };
        plan.append(Step::SaveAs(o, target.to_owned()), m)?;
        plan.check_downloads(&m.signal)?;
        Ok(plan)
    }

    pub fn prepare_download(
        connection: Connection,
        prefix: String,
        items: Vec<Object>,
        dir: PathBuf,
        m: &Meter,
    ) -> io::Result<Self> {
        Self::prepare_inner(
            connection,
            prefix,
            &mut items.into_iter().map(Change::Fetch),
            Some(dir),
            m,
            true,
        )
    }

    pub fn prepare(
        connection: Connection,
        prefix: String,
        changes: Vec<Change>,
        directory: Option<PathBuf>,
        m: &Meter,
    ) -> io::Result<Self> {
        Self::prepare_inner(
            connection,
            prefix,
            &mut changes.into_iter(),
            directory,
            m,
            false,
        )
    }

    fn prepare_inner(
        connection: Connection,
        prefix: String,
        changes: &mut dyn Iterator<Item = Change>,
        directory: Option<PathBuf>,
        m: &Meter,
        skip_conflicts: bool,
    ) -> io::Result<Self> {
        let mut changes = changes.peekable();
        let op = kind(changes.peek().ok_or_else(input)?);
        if !safe_prefix(&prefix)
            || !prefix.starts_with(&connection.profile.prefix)
            || (op == Kind::Download) != directory.is_some()
        {
            return Err(input());
        }
        connection.allow(&prefix, op)?;
        let directory = directory
            .map(|d| {
                if d.is_absolute() {
                    d.canonicalize()
                } else {
                    Err(input())
                }
            })
            .transpose()?;
        let mut plan = Self {
            connection: connection.clone(),
            prefix: prefix.clone(),
            directory,
            verified: None,
            sheet: Sheet::new()?,
            kind: op,
        };
        if connection.is_files() {
            plan.prepare_files(changes, m)?;
            if plan.is_ftp_upload() {
                plan.scan_ftp_conflicts(&m.signal)?;
            }
            plan.sheet.file.flush()?;
            plan.validate_scope(&m.signal)?;
            if skip_conflicts {
                plan.filter_downloads(&m.signal, true)?;
                plan.sheet.exclusive_dirs = true;
            } else if op == Kind::Download {
                plan.check_downloads(&m.signal)?;
            }
            return Ok(plan);
        }
        let mut roots = HashSet::new();
        run(Some(&connection), &m.signal, async {
            let client = Client::new(&connection)?;
            for change in changes {
                m.signal.check()?;
                if kind(&change) != op
                    || !(if matches!(change, Change::Folder(_)) {
                        folder_path(change.name())
                    } else if matches!(
                        change,
                        Change::Fetch(_) | Change::Delete(_) | Change::Duplicate(_)
                    ) {
                        component(change.name())
                    } else {
                        name(change.name())
                    })
                {
                    return Err(input());
                }
                let mut dest = format!("{prefix}{}", change.name());
                let folder = matches!(
                    &change,
                    Change::Folder(_)
                        | Change::Fetch(Object { folder: true, .. })
                        | Change::Duplicate(Object { folder: true, .. })
                        | Change::Delete(Object { folder: true, .. })
                        | Change::Rename(Object { folder: true, .. }, _)
                );
                if folder {
                    dest.push('/')
                }
                checked_key(&dest)?;
                if !roots.insert(dest.clone()) {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                match change {
                    Change::Upload(path) => plan.upload_tree(&path, &dest, 0, m)?,
                    Change::Folder(_) => {
                        absent_tree(&client, &dest, &m.signal).await?;
                        plan.append(Step::Folder(dest), m)?;
                    }
                    Change::Duplicate(o) => {
                        if o.owner != connection.profile.id
                            || !o.key.starts_with(&connection.profile.prefix)
                            || !component(&o.name)
                            || o.key == dest
                            || o.folder && dest.starts_with(&o.key)
                        {
                            return Err(input());
                        }
                        if o.folder {
                            if !safe_prefix(&o.key) || o.key.is_empty() {
                                return Err(input());
                            }
                            absent_tree(&client, &dest, &m.signal).await?;
                            plan.remote_tree(&client, &o.key, &dest, m).await?;
                        } else {
                            plan.remote(o, dest, m)?;
                        }
                    }
                    Change::Delete(o) | Change::Fetch(o) | Change::Rename(o, _) => {
                        if o.owner != connection.profile.id
                            || !component(&o.name)
                            || o.key
                                != format!("{prefix}{}{}", o.name, if o.folder { "/" } else { "" })
                        {
                            return Err(input());
                        }
                        if op == Kind::Rename && dest == o.key {
                            return Err(input());
                        }
                        if o.folder {
                            if op == Kind::Rename {
                                absent_tree(&client, &dest, &m.signal).await?;
                            }
                            plan.remote_tree(&client, &o.key, &dest, m).await?;
                        } else {
                            connection.check_object(&o)?;
                            plan.remote(o, dest, m)?;
                        }
                    }
                }
            }
            if plan.count() == 0 {
                return Err(io::ErrorKind::NotFound.into());
            }
            plan.sheet.file.flush()?;
            plan.validate_scope(&m.signal)?;
            if skip_conflicts {
                plan.filter_downloads(&m.signal, true)?;
                plan.sheet.exclusive_dirs = true;
                m.counters.found.store(plan.count(), Ordering::Relaxed);
                m.counters.size.store(plan.size(), Ordering::Relaxed);
            } else if op == Kind::Download {
                plan.check_downloads(&m.signal)?;
            }
            Ok(())
        })?;
        Ok(plan)
    }

    pub(super) fn upload_tree(
        &mut self,
        path: &Path,
        key: &str,
        depth: usize,
        m: &Meter,
    ) -> io::Result<()> {
        m.signal.check()?;
        checked_key(key)?;
        if depth > 128 || !path.is_absolute() || path.to_str().is_none() {
            return Err(input());
        }
        let meta = path.symlink_metadata()?;
        if crate::blocked(&meta) {
            return Err(input());
        }
        if meta.is_file() {
            if meta.len()
                > (5u64 << 40)
                    - if self.connection.profile.r2 {
                        MAX_SINGLE
                    } else {
                        0
                    }
            {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            return self.append(
                Step::Put(path.into(), key.into(), meta.len(), meta.modified()?, None),
                m,
            );
        }
        if !meta.is_dir() {
            return Err(input());
        }
        let _guard = directory_guard(path)?;
        let mut empty = !self.connection.is_files();
        if !empty {
            self.append(Step::Folder(format!("{key}/")), m)?;
        }
        for item in path.read_dir()? {
            let child = item?.path();
            let child_name = child
                .file_name()
                .and_then(|v| v.to_str())
                .filter(|s| name(s))
                .ok_or_else(input)?;
            self.upload_tree(&child, &format!("{key}/{child_name}"), depth + 1, m)?;
            empty = false;
        }
        if empty {
            let marker = format!("{key}/");
            checked_key(&marker)?;
            self.append(Step::Folder(marker), m)?;
        }
        Ok(())
    }

    fn remote(&mut self, o: Object, dest: String, m: &Meter) -> io::Result<()> {
        self.connection.check_object(&o)?;
        let row = match self.kind {
            Kind::Download => {
                let rel = o.key.strip_prefix(&self.prefix).ok_or_else(input)?;
                let target = download::relative(rel)?;
                Step::Fetch(o, target)
            }
            Kind::Delete => Step::Remove(o),
            Kind::Rename | Kind::Duplicate => {
                checked_key(&dest)?;
                if o.size > MAX_SINGLE {
                    return Err(io::ErrorKind::FileTooLarge.into());
                }
                Step::Copy(o, dest)
            }
            _ => return Err(input()),
        };
        self.append(row, m)
    }
    async fn remote_tree(
        &mut self,
        client: &Client<'_>,
        src: &str,
        dest: &str,
        m: &Meter,
    ) -> io::Result<()> {
        let before = self.count();
        let mut token = None;
        let mut last = String::new();
        loop {
            let mut limit = 4 * 1024 * 1024;
            let xml = client
                .page(src, token.as_deref(), true, &mut limit, &m.signal)
                .await?;
            token = flat(&xml, src, |key, tag, size| {
                // 按键升序遍历, 防止重复分页和越界前缀. 非有序端点停止, 不提交不完整清单.
                if key <= last.as_str() {
                    return Err(invalid());
                }
                last.clear();
                last.push_str(key);
                let suffix = key.strip_prefix(src).ok_or_else(invalid)?;
                self.remote(
                    Object {
                        rights: Default::default(),
                        name: key
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .ok_or_else(invalid)?
                            .into(),
                        size,
                        folder: false,
                        modified: None,
                        etag: Some(tag.into()),
                        owner: self.connection.profile.id.clone(),
                        key: key.into(),
                    },
                    format!("{dest}{suffix}"),
                    m,
                )
            })?;
            if token.is_none() {
                break;
            }
        }
        if self.count() == before {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(())
    }
}

async fn absent_tree(client: &Client<'_>, prefix: &str, p: &Progress) -> io::Result<()> {
    let mut limit = 4 * 1024 * 1024;
    let xml = client.page(prefix, None, true, &mut limit, p).await?;
    flat(&xml, prefix, |_, _, _| {
        Err(io::ErrorKind::AlreadyExists.into())
    })?;
    Ok(())
}

pub(in crate::remote::object) fn flat(
    xml: &[u8],
    prefix: &str,
    mut visit: impl FnMut(&str, &str, u64) -> io::Result<()>,
) -> io::Result<Option<String>> {
    let doc = roxmltree::Document::parse_with_options(
        std::str::from_utf8(xml).map_err(|_| invalid())?,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 80000,
        },
    )
    .map_err(|_| invalid())?;
    let root = doc.root_element();
    if root.tag_name().name() != "ListBucketResult"
        || field(root, "Prefix")?.is_some_and(|s| s != prefix)
        || field(root, "EncodingType")?.is_some_and(|s| !s.is_empty())
        || field(root, "Delimiter")?.is_some_and(|s| !s.is_empty())
    {
        return Err(invalid());
    }
    let mut count = 0;
    for node in root.children().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "CommonPrefixes" | "Error" => return Err(invalid()),
            "Contents" => {}
            _ => continue,
        }
        count += 1;
        let key = field(node, "Key")?.ok_or_else(invalid)?;
        let size = field(node, "Size")?
            .ok_or_else(invalid)?
            .parse()
            .map_err(|_| invalid())?;
        let tag = field(node, "ETag")?
            .filter(|s| valid_etag(s))
            .ok_or_else(invalid)?;
        checked_key(key)?;
        if count > 1000 || !key.starts_with(prefix) || key.ends_with('/') && size != 0 {
            return Err(invalid());
        }
        visit(key, tag, size)?;
    }
    match (
        field(root, "IsTruncated")?,
        field(root, "NextContinuationToken")?,
    ) {
        (Some("false"), None) => Ok(None),
        (Some("true"), Some(t))
            if count > 0
                && !t.is_empty()
                && t.len() <= 8192
                && !t.chars().any(char::is_control) =>
        {
            Ok(Some(t.into()))
        }
        _ => Err(invalid()),
    }
}
