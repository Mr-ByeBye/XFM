//! 文件协议使用目录提供的信息, 未知权限由实际操作判断. 对象存储只在用户明确选择时验证
use super::{batch::Kind, transport::Client, *};
use reqwest::{Method, header};
use ring::rand::{SecureRandom, SystemRandom};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct FtpAccess {
    pub upload: bool,
    pub folder: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Unknown,
    ReadOnly,
    WriteDenied,
    DeleteDenied,
    Verified,
    Ftp(FtpAccess),
}

impl Access {
    pub fn can_write(self) -> bool {
        match self {
            Self::Ftp(a) => a.upload,
            _ => !matches!(self, Self::ReadOnly | Self::WriteDenied),
        }
    }
    pub fn can_create(self) -> bool {
        match self {
            Self::Ftp(a) => a.folder,
            _ => self.can_write(),
        }
    }
    pub fn can_delete(self) -> bool {
        match self {
            Self::Ftp(_) => true,
            _ => self.can_write() && self != Self::DeleteDenied,
        }
    }
}

#[derive(Default)]
pub(super) struct Checks(Mutex<Vec<(String, Access, std::time::SystemTime)>>);

pub struct CheckResult {
    pub access: Access,
    pub remaining_key: Option<String>,
}

impl Connection {
    pub(super) fn record_access(&self, prefix: &str, hint: Option<Access>) {
        if let Ok(mut items) = self.permissions.0.lock() {
            items.retain(|(path, _, _)| path != prefix);
            if let Some(access) = hint {
                if items.len() >= 64 {
                    items.remove(0);
                }
                items.push((prefix.into(), access, std::time::SystemTime::now()));
            }
        }
    }
    pub fn is_read_only(&self) -> bool {
        self.files
            .as_ref()
            .and_then(|r| r.ftp)
            .map_or(self.profile.read_only, |opt| !opt.writable)
    }
    pub fn access(&self, prefix: &str) -> Access {
        self.access_info(prefix).0
    }
    pub fn access_info(&self, prefix: &str) -> (Access, Option<std::time::SystemTime>) {
        if self.is_bucket_list() || self.is_read_only() || !self.connected() {
            return (Access::ReadOnly, None);
        }
        let Ok(items) = self.permissions.0.lock() else {
            return (Access::ReadOnly, None);
        };
        // 父目录的限制向下继承. 允许在有单独策略的子目录显式重新检查.
        items
            .iter()
            .filter(|(path, state, _)| {
                prefix == path
                    || (!matches!(state, Access::Verified | Access::Ftp(_))
                        && prefix.starts_with(path))
            })
            .max_by_key(|(path, _, _)| path.len())
            .map_or((Access::Unknown, None), |(_, a, time)| (*a, Some(*time)))
    }

    pub(super) fn restricted_children(&self, prefix: &str) -> io::Result<bool> {
        let items = self.permissions.0.lock().map_err(|_| invalid())?;
        Ok(items.iter().any(|(path, state, _)| {
            path.starts_with(prefix) && (!state.can_delete() || matches!(state, Access::Ftp(_)))
        }))
    }
    pub(super) fn allow(&self, prefix: &str, kind: Kind) -> io::Result<()> {
        let access = self.access(prefix);
        let permitted = match kind {
            Kind::Download => true,
            Kind::Upload | Kind::Duplicate => access.can_write(),
            Kind::Folder => access.can_create(),
            Kind::Rename | Kind::Delete | Kind::Cleanup => access.can_delete(),
        };
        if permitted {
            Ok(())
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }

    pub fn check_permissions(&self, prefix: &str) -> io::Result<CheckResult> {
        if self.is_bucket_list() || self.is_read_only() || !self.connected() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if self.is_files() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if !safe_prefix(prefix) || !prefix.starts_with(&self.profile.prefix) {
            return Err(input());
        }
        let mut bytes = [0; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| io::ErrorKind::Other)?;
        let name = format!(".xfm-check-{}", hex(&bytes));
        let key = format!("{prefix}{name}");
        if key.len() > 1024 {
            return Err(input());
        }
        // PUT 发出后即使关闭标签也必须继续尝试复核和清理, 不能沿用列表的取消信号.
        let p = Progress::default();
        let mut remaining_key = None;
        let outcome = run(None, &p, async {
            let client = Client::new(self)?;
            client.preflight_create(&key, &p).await?;
            let data = hex(&bytes);
            let hash = hex(&Sha256::digest(data.as_bytes()));
            let size = data.len() as u64;
            remaining_key = Some(key.clone());
            let response = client
                .write_request(
                    Method::PUT,
                    &key,
                    &[("if-none-match", "*")],
                    Some((data.into(), size, &hash)),
                    &p,
                )
                .await;
            let response = match response {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    remaining_key = None;
                    return Ok(Access::WriteDenied);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    remaining_key = None;
                    return Err(e);
                }
                other => other?,
            };
            let tag = response
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok())
                .filter(|s| listing::valid_etag(s))
                .ok_or_else(invalid)?;
            let item = Object {
                rights: Default::default(),
                name,
                key: key.clone(),
                size,
                etag: Some(tag.into()),
                folder: false,
                modified: None,
                owner: self.profile.id.clone(),
            };
            client.verify(&item, &p).await?;
            match client.remove_verified(&item, &p).await {
                Ok(()) => {
                    remaining_key = None;
                    Ok(Access::Verified)
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(Access::DeleteDenied),
                Err(e) => Err(e),
            }
        });
        let access = match outcome {
            Ok(a) => a,
            Err(_) if remaining_key.is_some() => Access::Unknown,
            Err(e) => return Err(e),
        };
        if access != Access::Unknown {
            self.record_access(prefix, Some(access));
        }
        Ok(CheckResult {
            access,
            remaining_key,
        })
    }
}
