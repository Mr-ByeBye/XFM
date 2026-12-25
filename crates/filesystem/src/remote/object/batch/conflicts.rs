//! 仅记录本次清单中实际冲突的 FTP 顶层项目. 覆盖许可与原版本绑定, 不传给重试清单
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Conflicts {
    targets: BTreeMap<String, Option<String>>,
    overwrite: Option<bool>,
}
impl Conflicts {
    pub(super) fn skip(&self, prefix: &str, key: &str) -> io::Result<bool> {
        if self.targets.is_empty() {
            return Ok(false);
        }
        let rel = key.strip_prefix(prefix).ok_or_else(input)?;
        let root = &key[..prefix.len() + rel.find('/').unwrap_or(rel.len())];
        // 未确认前, 只排除必定跳过的目录, 类型冲突和不可覆盖项
        Ok(match self.targets.get(root) {
            Some(None) => true,
            Some(Some(_)) => self.overwrite == Some(false),
            None => false,
        })
    }
    pub(super) fn approved(&self, key: &str) -> Option<&str> {
        if self.overwrite != Some(true) {
            return None;
        }
        self.targets.get(key)?.as_deref()
    }
}

impl Plan {
    pub fn ftp_conflicts(&self) -> impl Iterator<Item = (&str, bool)> {
        self.sheet
            .ftp
            .targets
            .iter()
            .map(|(key, version)| (key.as_str(), version.is_some()))
    }

    pub fn choose_ftp_overwrite(&mut self, overwrite: bool) {
        self.sheet.ftp.overwrite = Some(overwrite);
    }

    pub fn is_ftp_upload(&self) -> bool {
        self.kind == Kind::Upload && self.connection.profile.ftp.is_some()
    }

    pub fn scan_ftp_conflicts(&mut self, p: &Progress) -> io::Result<()> {
        if !self.is_ftp_upload() {
            return Err(input());
        }
        self.sheet.ftp = Conflicts::default();
        let rows = self.connection.with_files(p, |s| {
            let rows = s.list(&self.prefix, p)?;
            p.check()?;
            self.connection
                .record_access(&self.prefix, s.directory_access().map(Access::Ftp));
            Ok(rows)
        })?;
        let mut entries = std::collections::HashMap::new();
        for e in &rows {
            entries
                .entry(e.name.to_lowercase())
                .and_modify(|item| *item = None)
                .or_insert(Some(e));
        }
        let mut targets = BTreeMap::new();
        let n = self.count();
        let mut reader = self.sheet.reader()?;
        for _ in 0..n {
            p.check()?;
            let key = match read(&mut reader)? {
                Step::Put(_, k, ..) | Step::Folder(k) => k,
                _ => return Err(invalid()),
            };
            let rel = key
                .strip_prefix(&self.prefix)
                .ok_or_else(input)?
                .trim_end_matches('/');
            if rel.contains('/') {
                continue;
            }
            if let Some(item) = entries.get(&rel.to_lowercase()) {
                let allowed = item
                    .filter(|e| {
                        e.rights.replaceable()
                            && e.name == rel
                            && !e.folder
                            && !key.ends_with('/')
                            && e.bytes.is_some()
                    })
                    .and_then(|e| e.version.clone());
                targets.insert(key.trim_end_matches('/').to_owned(), allowed);
            }
        }
        drop(reader);
        self.sheet.ftp.targets = targets;
        Ok(())
    }

    pub(super) fn filter_ftp_conflicts(&mut self, p: &Progress) -> io::Result<()> {
        if self.sheet.ftp.targets.is_empty() {
            return Ok(());
        }
        if self.sheet.ftp.overwrite.is_none() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut filtered = Sheet::new()?;
        filtered.ftp = std::mem::take(&mut self.sheet.ftp);
        let n = self.count();
        let mut reader = self.sheet.reader()?;
        for _ in 0..n {
            p.check()?;
            let row = read(&mut reader)?;
            let key = match &row {
                Step::Put(_, key, ..) | Step::Folder(key) => key,
                _ => return Err(invalid()),
            };
            if filtered.ftp.skip(&self.prefix, key)? {
                continue;
            }
            filtered.push(&row, None)?;
        }
        drop(reader);
        self.sheet = filtered;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ftp_conflicts_require_consent_and_skip_whole_folders() {
        for overwrite in [false, true] {
            let mut plan = Plan::probe(
                Connection::files(
                    crate::remote::Location::ftp(
                        "ftps://host/",
                        "",
                        String::new(),
                        xfm_core::FtpOptions {
                            writable: true,
                            ..Default::default()
                        },
                    )
                    .unwrap(),
                )
                .unwrap(),
                0,
            )
            .unwrap();
            plan.kind = Kind::Upload;
            plan.prefix = "sub/".into();
            plan.sheet
                .push(&Step::Folder("sub/folder/".into()), None)
                .unwrap();
            for name in ["folder/item", "same", "new"] {
                plan.sheet
                    .push(
                        &Step::Put(
                            name.into(),
                            format!("sub/{name}"),
                            1,
                            std::time::UNIX_EPOCH,
                            None,
                        ),
                        None,
                    )
                    .unwrap();
            }
            plan.sheet.ftp.targets.insert("sub/folder".into(), None);
            plan.sheet
                .ftp
                .targets
                .insert("sub/same".into(), Some("original".into()));
            let p = Progress::default();
            assert_eq!(
                plan.filter_ftp_conflicts(&p).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            plan.connection.record_access(
                "sub/",
                Some(Access::Ftp(FtpAccess {
                    upload: true,
                    folder: false,
                })),
            );
            plan.validate_scope(&p).unwrap();
            assert!(
                plan.sheet
                    .ftp
                    .skip("sub/", "sub/folder/nested/file")
                    .unwrap()
            );
            assert!(!plan.sheet.ftp.skip("sub/", "sub/same").unwrap());
            assert!(!plan.sheet.ftp.skip("sub/", "sub/folder2/item").unwrap());
            plan.choose_ftp_overwrite(overwrite);
            plan.filter_ftp_conflicts(&p).unwrap();
            assert_eq!(plan.count(), if overwrite { 2 } else { 1 });
            assert_eq!(
                plan.sheet.ftp.approved("sub/same"),
                overwrite.then_some("original")
            );
            assert_eq!(plan.sheet.ftp.approved("sub/new"), None);
            assert_eq!(plan.sheet.ftp.approved("sub/folder"), None);
            assert!(plan.sample().iter().all(|s| !s.contains("folder")));
        }
    }
}
