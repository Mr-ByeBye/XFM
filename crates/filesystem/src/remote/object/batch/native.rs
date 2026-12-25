//! WebDAV / SFTP / FTP 使用真实目录, 目录删除在子项之后执行, 重命名使用单次服务端请求
use super::*;
use execute::{Created, ensure_directory};
use files::Session;
use scan::checked_key;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpUploadCheck {
    MetadataMatched,
    Unconfirmed,
}
impl std::fmt::Display for SftpUploadCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SFTP upload check: {self:?}")
    }
}
impl std::error::Error for SftpUploadCheck {}

fn uncertain_exit(e: &io::Error) -> bool {
    e.get_ref()
        .is_some_and(|v| v.is::<crate::remote::UncertainSftpExit>())
}
impl Plan {
    pub(super) fn execute_files(mut self, m: &Meter) -> io::Result<Option<Self>> {
        let c = self.connection.clone();
        let mut acknowledged = false;
        let outcome = c.with_files(&m.signal, |s| {
            let failures = self.apply_files(s, m)?;
            acknowledged = failures.is_none();
            Ok(failures)
        });
        match outcome {
            Ok(None) => Ok(None),
            Ok(Some(failures)) => {
                self.sheet = failures;
                Ok(Some(self))
            }
            Err(e) if self.kind == Kind::Upload && uncertain_exit(&e) => {
                // 仅在每个写入和最终改名都已确认时回查. 不重放清单, 不重读文件内容
                let matched = acknowledged && self.check_uploads(m);
                m.signal.check()?;
                let state = if matched && c.connected() {
                    SftpUploadCheck::MetadataMatched
                } else {
                    SftpUploadCheck::Unconfirmed
                };
                Err(io::Error::new(io::ErrorKind::ConnectionAborted, state))
            }
            Err(e) => Err(e),
        }
    }

    fn check_uploads(&mut self, m: &Meter) -> bool {
        let c = &self.connection;
        let count = self.count();
        if count == 0 || !c.connected() || m.signal.is_cancelled() {
            return false;
        }
        let result = c.with_files(&m.signal, |session| {
            let mut reader = self.sheet.reader()?;
            for _ in 0..count {
                m.signal.check()?;
                if !c.connected() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                match read(&mut reader)? {
                    Step::Put(_, key, len, ..) => {
                        session.check_uploaded(&key, Some(len), &m.signal)?
                    }
                    Step::Folder(key) => session.check_uploaded(&key, None, &m.signal)?,
                    _ => return Err(invalid()),
                }
            }
            Ok(())
        });
        // 第二次退出异常仍然只报告已收到的元数据, 不能把它转换成传输成功
        result.is_ok() || result.is_err_and(|e| uncertain_exit(&e))
    }

    pub(super) fn prepare_files(
        &mut self,
        changes: impl Iterator<Item = Change>,
        m: &Meter,
    ) -> io::Result<()> {
        let mut roots = HashSet::new();
        let mut trees = Vec::new();
        let mut folders = HashSet::new();
        for change in changes {
            m.signal.check()?;
            if scan::kind(&change) != self.kind {
                return Err(input());
            }
            let name = change.name();
            if !match change {
                Change::Folder(_) => folder_path(name),
                Change::Fetch(_) | Change::Delete(_) => component(name),
                _ => scan::name(name),
            } {
                return Err(input());
            }
            let dest = format!("{}{name}", self.prefix);
            checked_key(&dest)?;
            if !roots.insert(dest.clone()) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            match change {
                Change::Upload(path) => self.upload_tree(&path, &dest, 0, m)?,
                Change::Folder(path) => {
                    let mut key = self.prefix.clone();
                    for part in path.split('/') {
                        key.push_str(part);
                        key.push('/');
                        if folders.insert(key.clone()) {
                            self.append(Step::Folder(key.clone()), m)?
                        }
                    }
                }
                Change::Duplicate(_) => return Err(io::ErrorKind::Unsupported.into()),
                Change::Rename(o, _) | Change::Fetch(o) | Change::Delete(o) => {
                    let suffix = if o.folder { "/" } else { "" };
                    if o.owner != self.connection.profile.id
                        || !component(&o.name)
                        || o.key != format!("{}{}{suffix}", self.prefix, o.name)
                        || o.etag.is_none()
                    {
                        return Err(input());
                    }
                    if self.kind == Kind::Delete
                        && self.connection.profile.ftp.is_some()
                        && !o.rights.deletable()
                    {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    if self.kind == Kind::Rename {
                        if !o.rights.renamable() {
                            return Err(io::ErrorKind::PermissionDenied.into());
                        }
                        if !o.folder && o.etag.as_deref().is_some_and(|v| v.starts_with("missing:"))
                        {
                            return Err(invalid());
                        }
                        let target = format!("{dest}{suffix}");
                        if o.key == target {
                            return Err(input());
                        }
                        self.append(Step::Copy(o, target), m)?;
                    } else if o.folder {
                        trees.push(o)
                    } else {
                        self.file_step(o, m)?
                    }
                }
            }
        }
        if !trees.is_empty() {
            let c = self.connection.clone();
            c.with_files(&m.signal, |s| {
                let mut stack: Vec<_> = trees.into_iter().map(|o| (o, false)).collect();
                let mut used: usize = stack.iter().map(|(o, _)| o.key.len()).sum();
                while let Some((mut o, visited)) = stack.pop() {
                    m.signal.check()?;
                    used -= o.key.len();
                    if visited || !o.folder {
                        self.file_step(o, m)?;
                        continue;
                    }
                    checked_key(&o.key)?;
                    let version = (self.kind == Kind::Delete).then_some(&mut o.etag);
                    let rows = files::list(&c, s, &o.key, &m.signal, version)?;
                    if self.kind == Kind::Delete && c.profile.ftp.is_some() && !rows.is_empty() {
                        return Err(io::ErrorKind::DirectoryNotEmpty.into());
                    }
                    if self.kind == Kind::Delete {
                        used += o.key.len();
                        stack.push((o, true))
                    } else if rows.is_empty() {
                        self.file_step(o, m)?;
                    }
                    for child in rows {
                        used += child.key.len();
                        if stack.len() > 32768 || used > 16 * 1024 * 1024 {
                            return Err(io::ErrorKind::FileTooLarge.into());
                        }
                        stack.push((child, false));
                    }
                }
                Ok(())
            })?;
        }
        if self.count() == 0 {
            return Err(input());
        }
        Ok(())
    }
    fn file_step(&mut self, o: Object, m: &Meter) -> io::Result<()> {
        checked_key(&o.key)?;
        if o.etag.is_none() && !(o.folder && self.kind == Kind::Delete) {
            return Err(invalid());
        }
        if self.kind == Kind::Delete {
            if !o.folder && o.etag.as_deref().is_some_and(|v| v.starts_with("missing:")) {
                return Err(invalid());
            }
            return self.append(Step::Remove(o), m);
        }
        let rel = o.key.strip_prefix(&self.prefix).ok_or_else(input)?;
        let mapped = download::relative(rel)?;
        self.append(Step::Fetch(o, mapped), m)
    }
    fn apply_files(&mut self, s: &mut dyn Session, m: &Meter) -> io::Result<Option<Sheet>> {
        let ftp = self.connection.profile.ftp.is_some();
        let conflicts = std::mem::take(&mut self.sheet.ftp);
        // 整批开始前只枚举一次当前目录, 避免传输大文件后才发现明确的名称冲突
        if matches!(self.kind, Kind::Upload | Kind::Folder | Kind::Rename) {
            let existing: HashSet<_> = s
                .list(&self.prefix, &m.signal)?
                .into_iter()
                .map(|e| e.name)
                .collect();
            let count = self.count();
            let mut reader = self.sheet.reader()?;
            for _ in 0..count {
                m.signal.check()?;
                let key = match read(&mut reader)? {
                    Step::Folder(k) | Step::Put(_, k, ..) | Step::Copy(_, k) => k,
                    _ => return Err(invalid()),
                };
                let name = key
                    .strip_prefix(&self.prefix)
                    .ok_or_else(input)?
                    .trim_end_matches('/');
                if !name.contains('/')
                    && existing.contains(name)
                    && conflicts.approved(&key).is_none()
                {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, key));
                }
            }
        }
        let mut failures = Sheet::new()?;
        failures.exclusive_dirs = self.sheet.exclusive_dirs;
        failures.origin_supported = self.sheet.origin_supported;
        let created = self.sheet.exclusive_dirs.then(Created::default);
        let count = self.count();
        let mut reader = self.sheet.reader()?;
        let connection = &self.connection;
        let prefix = &self.prefix;
        let base = self.directory.as_deref();
        let parallel = count >= 16
            && matches!(self.kind, Kind::Upload | Kind::Download)
            && connection
                .files
                .as_ref()
                .is_some_and(|loc| loc.url.scheme() == "https");
        std::thread::scope(|scope| -> io::Result<()> {
            // 只再借一个后台名额, 其余连接仍能浏览. 无空闲名额时按原顺序执行
            let (tx, rx) = std::sync::mpsc::sync_channel::<(Step, Option<Created>)>(1);
            let (reply, result) = std::sync::mpsc::sync_channel(1);
            let (ready, started) = std::sync::mpsc::sync_channel(1);
            let helper = parallel
                && std::thread::Builder::new()
                    .name("xfm-dav-transfer".into())
                    .spawn_scoped(scope, move || {
                        let mut signal = m.signal.clone();
                        signal.background = true;
                        let _ = connection.with_files(&signal, move |peer| {
                            if ready.send(()).is_err() {
                                return Ok(());
                            }
                            while let Ok((step, guards)) = rx.recv() {
                                let outcome = apply(
                                    peer,
                                    &step,
                                    prefix,
                                    base,
                                    guards.as_ref(),
                                    &m.child(),
                                    None,
                                );
                                if reply.send((step, outcome)).is_err() {
                                    break;
                                }
                            }
                            Ok(())
                        });
                    })
                    .is_ok()
                && started.recv().is_ok();

            let mut rows = (0..count).map(|_| read(&mut reader)).peekable();
            while let Some(row) = rows.next() {
                m.signal.check()?;
                if !connection.connected() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let row = row?;
                let pair = helper
                    && rows.peek().is_some_and(|next| {
                        next.as_ref().is_ok_and(|next| independent(&row, next))
                    });
                if pair {
                    let other = rows.next().ok_or_else(invalid)??;
                    // 首次进入目录时由主线程独占创建, 仅共享同一父链的句柄
                    let guards = if let (Step::Fetch(o, mapped), Some(chain)) = (&other, &created) {
                        let rel = mapped
                            .as_deref()
                            .unwrap_or(o.key.strip_prefix(prefix).ok_or_else(input)?);
                        let parent = rel.rsplit_once('/').map_or("", |v| v.0);
                        ensure_directory(base.ok_or_else(input)?, parent, Some(chain))?;
                        Some(Created::new(chain.borrow().clone()))
                    } else {
                        None
                    };
                    tx.send((other, guards)).map_err(|_| invalid())?;
                }
                let first = apply(
                    s,
                    &row,
                    prefix,
                    base,
                    created.as_ref(),
                    &m.child(),
                    ftp.then_some(&conflicts),
                );
                let second = if pair {
                    Some(result.recv().map_err(|_| invalid())?)
                } else {
                    None
                };
                for (step, outcome) in std::iter::once((row, first)).chain(second) {
                    if let Err(e) = outcome {
                        m.signal.check()?;
                        if e.get_ref()
                            .is_some_and(|err| err.is::<DirectoryVersionRequired>())
                        {
                            return Err(e);
                        }
                        if failures.count == 0 {
                            failures.dav_failure = e
                                .get_ref()
                                .and_then(|v| v.downcast_ref::<files::web::DavFailure>())
                                .cloned();
                        }
                        failures.push(&step, Some(e.kind()))?;
                    } else {
                        if matches!(step, Step::Copy(..) | Step::Remove(_)) {
                            m.counters
                                .transferred
                                .fetch_add(step.size(), Ordering::Relaxed);
                        }
                        m.counters.done.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if failures.count > 0 {
                    // 任一失败均停止派发, 不能把后续文件合入冲突目录或继续删除父项
                    for row in rows {
                        m.signal.check()?;
                        failures.push(&row?, Some(io::ErrorKind::Interrupted))?;
                    }
                    break;
                }
            }
            Ok(())
        })?;
        drop(reader);
        if failures.count == 0 {
            return Ok(None);
        }
        failures.file.flush()?;
        Ok(Some(failures))
    }
}

fn independent(a: &Step, b: &Step) -> bool {
    match (a, b) {
        (Step::Put(..), Step::Put(..)) => true,
        (Step::Fetch(x, _), Step::Fetch(y, _)) if !x.folder && !y.folder => {
            x.key.rsplit_once('/').map(|v| v.0) == y.key.rsplit_once('/').map(|v| v.0)
        }
        _ => false,
    }
}

fn apply(
    s: &mut dyn Session,
    row: &Step,
    prefix: &str,
    base: Option<&Path>,
    created: Option<&Created>,
    p: &Progress,
    ftp: Option<&conflicts::Conflicts>,
) -> io::Result<()> {
    match row {
        Step::Folder(key) => s.mkdir(key, p),
        Step::Copy(o, dest) => s.rename(&o.key, dest, o.etag.as_deref().ok_or_else(input)?, p),
        Step::Remove(o) if o.folder && o.etag.is_none() => {
            s.remove_unversioned_directory(&o.key, p)
        }
        Step::Remove(o) => s.remove(
            &o.key,
            if o.folder && ftp.is_none() {
                ""
            } else {
                o.etag.as_deref().ok_or_else(input)?
            },
            p,
        ),
        Step::Fetch(o, mapped) => {
            let raw = o.key.strip_prefix(prefix).ok_or_else(input)?;
            if download::relative(raw)? != *mapped {
                return Err(input());
            }
            let rel = mapped.as_deref().unwrap_or(raw);
            let (parent, name) = rel.rsplit_once('/').unwrap_or(("", rel));
            let (dir, _guards) = ensure_directory(base.ok_or_else(input)?, parent, created)?;
            if o.folder {
                return Ok(());
            }
            files::fetch(s, o, &dir, p, None, name)
        }
        Step::SaveAs(o, name) => {
            let (dir, _guards) = ensure_directory(base.ok_or_else(input)?, "", None)?;
            files::fetch(s, o, &dir, p, None, name)
        }
        Step::Put(path, key, n, modified, _) => {
            let mut guards = Vec::new();
            for ancestor in path.ancestors().skip(1) {
                if ancestor.parent().is_none() {
                    break;
                }
                guards.push(crate::remote::object::upload_parent_guard(ancestor)?);
            }
            let meta = path.symlink_metadata()?;
            if !meta.is_file() || meta.is_symlink() || crate::blocked(&meta) {
                return Err(input());
            }
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.share_mode(1).custom_flags(0x00200000);
            }
            let file = options.open(path)?;
            let check = || -> io::Result<()> {
                let meta = file.metadata()?;
                if !meta.is_file()
                    || crate::blocked(&meta)
                    || meta.len() != *n
                    || meta.modified()? != *modified
                {
                    return Err(invalid());
                }
                Ok(())
            };
            check()?;
            let parent = &key[..key.rfind('/').map_or(0, |i| i + 1)];
            use ring::rand::{SecureRandom, SystemRandom};
            let mut nonce = [0; 16];
            SystemRandom::new()
                .fill(&mut nonce)
                .map_err(|_| io::ErrorKind::Other)?;
            // 老式 FTP LIST 常隐藏点开头的项目, 临时文件必须能回查
            let marker = if ftp.is_some() { "" } else { "." };
            let temp = format!("{parent}{marker}xfm-{}.part", hex(&nonce));
            let upload = files::Upload {
                temp: &temp,
                target: key,
                replace: ftp.and_then(|v| v.approved(key)),
            };
            s.put(upload, file.try_clone()?, *n, p)?;
            check()?;
            p.check()?;
            s.publish(upload.temp, upload.target, upload.replace, p)
        }
        Step::Mode(_) | Step::Cleanup(..) => Err(input()),
    }
}
