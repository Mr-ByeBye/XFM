use super::*;

#[derive(Debug)]
struct Blocked(Vec<String>);
impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("permission denied for one or more prefixes")
    }
}
impl std::error::Error for Blocked {}

impl Plan {
    pub fn blocked_keys(error: &io::Error) -> Option<&[String]> {
        error
            .get_ref()?
            .downcast_ref::<Blocked>()
            .map(|b| b.0.as_slice())
    }
    // 外层目录可以写入不代表已知拒绝的子目录也能写入. 仅当存在限制时再扫描临时清单.
    pub(super) fn validate_scope(&mut self, signal: &Progress) -> io::Result<()> {
        if self.kind == Kind::Download || !self.connection.restricted_children(&self.prefix)? {
            return Ok(());
        }
        let mut blocked = Vec::new();
        for sheet in std::iter::once(&mut self.sheet).chain(self.verified.iter_mut()) {
            let count = sheet.count;
            let mut reader = sheet.reader()?;
            for _ in 0..count {
                signal.check()?;
                let mut check = |key: &str, kind| {
                    let directory = key.rfind('/').map_or("", |pos| &key[..=pos]);
                    if self.connection.allow(directory, kind).is_err() && blocked.len() < 8 {
                        blocked.push(key.to_owned());
                    }
                };
                match read(&mut reader)? {
                    Step::Put(_, key, ..) | Step::Folder(key) => check(&key, Kind::Upload),
                    Step::Remove(o) | Step::Cleanup(o, _) => check(&o.key, Kind::Delete),
                    Step::Copy(o, key) => {
                        check(&key, Kind::Duplicate);
                        if self.kind == Kind::Rename {
                            check(&o.key, Kind::Rename);
                        }
                    }
                    _ => return Err(invalid()),
                }
                if blocked.len() >= 8 {
                    break;
                }
            }
        }
        if blocked.is_empty() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                Blocked(blocked),
            ))
        }
    }
}
