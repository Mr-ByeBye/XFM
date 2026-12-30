use super::*;
use std::sync::Arc;
use xfm_core::menu_apps::Catalog;

#[cfg(target_os = "macos")]
pub mod mac;

// 可执行绑定只属于本机配置, 不从会话导入或跨设备恢复
pub type Loaded = Result<Option<Arc<Catalog>>, io::ErrorKind>;
const CONFIG: &str = "menu-apps.json";
pub(super) fn load(root: &Path) -> Loaded {
    let Some(bytes) = read_bytes(&root.join(CONFIG)).map_err(|e| e.kind())? else {
        return Ok(None);
    };
    let data: Catalog = serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if !data.valid() {
        return Err(io::ErrorKind::InvalidData);
    }
    Ok(Some(Arc::new(data)))
}

pub fn save(root: &Path, expected: Option<&Catalog>, new: &Catalog) -> io::Result<()> {
    if !new.valid()
        || new.revision
            != expected
                .map_or(0, |x| x.revision)
                .checked_add(1)
                .ok_or(io::ErrorKind::InvalidData)?
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("menu-apps.lock"))?;
    lock.try_lock()?;
    let path = root.join(CONFIG);
    let current = read_bytes(&path)?;
    let old = current
        .as_deref()
        .map(serde_json::from_slice::<Catalog>)
        .transpose()?;
    if old.as_ref() != expected {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let data = serde_json::to_vec_pretty(new)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(bytes) = current {
        atomic_write(root, &root.join("menu-apps.previous.json"), &bytes)?;
    }
    atomic_write(root, &path, &data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_or_concurrently_changed_settings_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut data = Catalog {
            revision: 1,
            ..Catalog::default()
        };
        save(root, None, &data).unwrap();
        assert!(save(root, None, &data).is_err());
        let first = load(root).unwrap().unwrap();
        data.revision += 1;
        save(root, Some(&first), &data).unwrap();
        assert_eq!(
            serde_json::from_slice::<Catalog>(
                &fs::read(root.join("menu-apps.previous.json")).unwrap()
            )
            .unwrap(),
            *first
        );
        fs::write(root.join(CONFIG), b"broken").unwrap();
        assert!(load(root).is_err());
        assert!(save(root, Some(&first), &data).is_err());
        assert_eq!(fs::read(root.join(CONFIG)).unwrap(), b"broken")
    }
}
