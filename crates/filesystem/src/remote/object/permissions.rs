//! 列表权限不能推出写入和删除权限. 只在用户明确选择时验证, 结果随连接释放.
use super::{batch::Kind, transport::Client, *};
use reqwest::{Method, header};
use ring::rand::{SecureRandom, SystemRandom};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Access {
    #[default]
    Unknown,
    ReadOnly,
    WriteDenied,
    DeleteDenied,
    Verified,
}

impl Access {
    pub fn can_write(self) -> bool {
        !matches!(self, Self::ReadOnly | Self::WriteDenied)
    }
    pub fn can_delete(self) -> bool {
        self.can_write() && self != Self::DeleteDenied
    }
}

#[derive(Default)]
pub(super) struct Checks(Mutex<Vec<(String, Access, std::time::SystemTime)>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeIssue {
    Write,
    ReadBack,
    Changed,
    NoVersion,
    Cleanup,
}

pub struct CheckResult {
    pub issue: Option<ProbeIssue>,
    pub access: Access,
    pub remaining_key: Option<String>,
}

impl Connection {
    pub fn access(&self, prefix: &str) -> Access {
        self.access_info(prefix).0
    }
    pub fn access_info(&self, prefix: &str) -> (Access, Option<std::time::SystemTime>) {
        if self.is_bucket_list() || self.profile.read_only || !self.connected() {
            return (Access::ReadOnly, None);
        }
        let Ok(items) = self.permissions.0.lock() else {
            return (Access::ReadOnly, None);
        };
        // 父目录的限制向下继承. 允许在有单独策略的子目录显式重新检查.
        items
            .iter()
            .filter(|(path, state, _)| {
                prefix == path || (*state != Access::Verified && prefix.starts_with(path))
            })
            .max_by_key(|(path, _, _)| path.len())
            .map_or((Access::Unknown, None), |(_, a, time)| (*a, Some(*time)))
    }

    pub(super) fn restricted_children(&self, prefix: &str) -> io::Result<bool> {
        let items = self.permissions.0.lock().map_err(|_| invalid())?;
        Ok(items
            .iter()
            .any(|(path, state, _)| path.starts_with(prefix) && !state.can_delete()))
    }
    pub(super) fn allow(&self, prefix: &str, kind: Kind) -> io::Result<()> {
        let access = self.access(prefix);
        let permitted = match kind {
            Kind::Download => true,
            Kind::Upload | Kind::Folder | Kind::Duplicate => access.can_write(),
            Kind::Delete | Kind::Cleanup | Kind::Rename => access.can_delete(),
        };
        if permitted {
            Ok(())
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }

    pub fn check_permissions(&self, prefix: &str) -> io::Result<CheckResult> {
        if self.is_bucket_list() || self.profile.read_only || !self.connected() {
            return Err(io::ErrorKind::PermissionDenied.into());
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
        let mut issue = None;
        let outcome = if let Some(root) = self
            .files
            .as_ref()
            .filter(|root| root.url.scheme() == "https")
        {
            let _permit = Permit::acquire(p.background)?;
            let mut content = [0u8; 16];
            SystemRandom::new()
                .fill(&mut content)
                .map_err(|_| io::ErrorKind::Other)?;
            files::web::Dav::new(root)?.probe(&key, &content, &p, &mut remaining_key, &mut issue)
        } else if self.is_files() {
            self.with_files(&p, |s| {
                files::probe(s, &key, &bytes, &p, &mut remaining_key)
            })
        } else {
            run(None, &p, async {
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
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        Ok(Access::DeleteDenied)
                    }
                    Err(e) => Err(e),
                }
            })
        };
        let access = match outcome {
            Ok(a) => a,
            Err(_) if remaining_key.is_some() => Access::Unknown,
            Err(e) => return Err(e),
        };
        if access != Access::Unknown {
            let mut items = self.permissions.0.lock().unwrap_or_else(|e| e.into_inner());
            items.retain(|(s, _, _)| s != prefix);
            if items.len() >= 64 {
                items.remove(0);
            }
            items.push((prefix.into(), access, std::time::SystemTime::now()));
        }
        Ok(CheckResult {
            issue: issue.filter(|_| access == Access::Unknown),
            access,
            remaining_key,
        })
    }
}
