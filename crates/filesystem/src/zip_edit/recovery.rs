//! 每个保存任务单独登记. 重启只扫描当前配置目录内的记录, 不搜索磁盘或自动恢复用户文件
use super::*;

const PREFIX: &str = ".xfm-zip-";
const JOURNALS: &str = "zip-recovery";

pub(super) struct Scratch {
    pub dir: PathBuf,
    journal: Option<tempfile::NamedTempFile>,
}
impl Scratch {
    pub fn create(dest: &Path, profile: Option<&Path>) -> io::Result<Self> {
        let parent = dest.parent().ok_or(InvalidInput)?;
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(16)
            .tempdir_in(parent)?
            .keep();
        let mut scratch = Self { dir, journal: None };
        if let Some(profile) = profile {
            let root = profile.join(JOURNALS);
            fs::create_dir_all(&root)?;
            if crate::blocked(&fs::symlink_metadata(&root)?) {
                return Err(Unsupported.into());
            }
            let mut j = tempfile::Builder::new()
                .prefix("job-")
                .suffix(".json")
                .tempfile_in(&root)?;
            j.as_file().try_lock()?;
            serde_json::to_writer(&mut j, &("XFM-ZIP-1", dest, &scratch.dir))?;
            j.flush()?;
            j.as_file().sync_all()?;
            scratch.journal = Some(j);
        }
        Ok(scratch)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        // 只移除空目录. 还有文件或无法判断时保留记录, 供下次启动提示
        if let Err(e) = fs::remove_dir(&self.dir)
            && e.kind() != NotFound
            && let Some(j) = self.journal.take()
        {
            let _ = j.keep();
        }
    }
}

pub struct Recovery {
    pub dest: PathBuf,
    pub dir: PathBuf,
    record: PathBuf,
    stamp: stream::Signature,
}
impl Recovery {
    /// 用户确认查看后只清除未变化的操作记录, 不触碰压缩包或目录
    pub fn acknowledge(&self) -> io::Result<()> {
        stream::verify(&self.record, self.stamp, &AtomicBool::new(false))?;
        fs::remove_file(&self.record)
    }
}

fn read_record(path: PathBuf) -> Option<Recovery> {
    let mut file = stream::source(&path).ok()?;
    if file.metadata().ok()?.len() > 512 * 1024 {
        return None;
    }
    file.try_lock().ok()?;
    let mut buf = Vec::new();
    (&mut file)
        .take(512 * 1024 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    let (version, dest, dir): (String, PathBuf, PathBuf) = serde_json::from_slice(&buf).ok()?;
    let id = dir.file_name()?.to_str()?.strip_prefix(PREFIX)?;
    if version != "XFM-ZIP-1"
        || !dest.is_absolute()
        || !dir.is_absolute()
        || dest.parent() != dir.parent()
        || id.len() != 16
        || !id.bytes().all(|b| b.is_ascii_alphanumeric())
        || !dest.extension()?.eq_ignore_ascii_case("zip")
        || dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let (_, stamp) = stream::fingerprint(&mut file, &AtomicBool::new(false)).ok()?;
    Some(Recovery {
        dest,
        dir,
        record: path,
        stamp,
    })
}
pub fn interrupted(profile: &Path) -> io::Result<Vec<Recovery>> {
    let root = profile.join(JOURNALS);
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == NotFound => return Ok(Vec::new()),
        Ok(meta) if meta.is_dir() && !crate::blocked(&meta) => {}
        Err(e) => return Err(e),
        _ => return Err(Unsupported.into()),
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(root)?.take(1024) {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| s.starts_with("job-") && s.ends_with(".json"))
            && let Some(record) = read_record(path)
        {
            found.push(record);
            if found.len() == 8 {
                break;
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_saves_are_not_recovered_and_acknowledgement_keeps_all_payloads() {
        let profile = tempfile::tempdir().unwrap();
        let volume = tempfile::tempdir().unwrap();
        let dest = volume.path().join("计划.zip");
        fs::write(&dest, b"original").unwrap();
        let unrelated = volume.path().join(".xfm-zip-1234567890abcdef");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("updated.zip"), b"unrelated").unwrap();
        let scratch = Scratch::create(&dest, Some(profile.path())).unwrap();
        let recovery = scratch.dir.clone();
        fs::write(recovery.join("original.zip"), b"previous").unwrap();
        assert!(interrupted(profile.path()).unwrap().is_empty());
        drop(scratch);
        let mut records = interrupted(profile.path()).unwrap();
        assert_eq!(records.len(), 1);
        let job = records.pop().unwrap();
        assert_eq!(job.dest, dest);
        assert_eq!(job.dir, recovery);
        job.acknowledge().unwrap();
        assert!(interrupted(profile.path()).unwrap().is_empty());
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        assert_eq!(
            fs::read(recovery.join("original.zip")).unwrap(),
            b"previous"
        );
        assert_eq!(
            fs::read(unrelated.join("updated.zip")).unwrap(),
            b"unrelated"
        );
    }
    #[test]
    fn invalid_and_changed_records_are_never_removed() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        let work = Scratch::create(&root.join("a.zip"), Some(root)).unwrap();
        fs::write(work.dir.join("unknown"), b"keep").unwrap();
        drop(work);
        let job = interrupted(root).unwrap().pop().unwrap();
        fs::write(&job.record, b"foreign").unwrap();
        assert!(job.acknowledge().is_err());
        assert!(interrupted(root).unwrap().is_empty());
        assert_eq!(fs::read(job.record).unwrap(), b"foreign");
    }
}
