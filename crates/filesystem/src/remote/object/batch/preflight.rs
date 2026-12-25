//! 在任何对象 GET 和本地创建之前按实际目标检查整个清单, 包括没有单独标记的父目录.
use super::*;
use std::{collections::hash_map::RandomState, hash::BuildHasher, io::SeekFrom};

fn conflict(path: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{} - {path}", xfm_core::tr("下载目标名称冲突")),
    )
}

// 内存只保留桶头偏移, 键和冲突链落入自动清理的临时文件. 即使哈希相同也必须逐字比较.
struct Index {
    heads: Vec<u64>,
    file: File,
    hash: RandomState,
}
impl Index {
    fn new(count: u64) -> io::Result<Self> {
        Ok(Self {
            heads: vec![0; (count.clamp(64, 65536) as usize).next_power_of_two()],
            file: tempfile::tempfile()?,
            hash: RandomState::new(),
        })
    }
    fn insert(&mut self, target: &str, source: &str, directory: bool) -> io::Result<()> {
        let folded = target.to_uppercase();
        let slot = self.hash.hash_one(&folded) as usize % self.heads.len();
        let head = &mut self.heads[slot];
        let mut next = *head;
        let mut buf = Vec::new();
        while next != 0 {
            self.file.seek(SeekFrom::Start(next - 1))?;
            let mut header = [0u8; 13];
            self.file.read_exact(&mut header)?;
            let prev = u64::from_le_bytes(header[..8].try_into().map_err(|_| invalid())?);
            if prev >= next {
                return Err(invalid());
            }
            next = prev;
            let n = usize::from(u16::from_le_bytes([header[8], header[9]]));
            let m = usize::from(u16::from_le_bytes([header[10], header[11]]));
            buf.resize(n + m, 0);
            self.file.read_exact(&mut buf)?;
            if buf[..n] == *folded.as_bytes() {
                // 同一个真实目录可由多个子项引用, 不同来源不能因大小写或改名而混入同一目录.
                return if directory && header[12] == 1 && buf[n..] == *source.as_bytes() {
                    Ok(())
                } else {
                    Err(conflict(target))
                };
            }
        }
        let pos = self.file.seek(SeekFrom::End(0))?;
        buf.clear();
        buf.extend(head.to_le_bytes());
        buf.extend(
            u16::try_from(folded.len())
                .map_err(|_| input())?
                .to_le_bytes(),
        );
        buf.extend(
            u16::try_from(source.len())
                .map_err(|_| input())?
                .to_le_bytes(),
        );
        buf.push(directory as u8);
        buf.extend_from_slice(folded.as_bytes());
        buf.extend_from_slice(source.as_bytes());
        self.file.write_all(&buf)?;
        *head = pos + 1;
        Ok(())
    }
}

impl Plan {
    pub(super) fn check_downloads(&mut self, signal: &Progress) -> io::Result<()> {
        self.filter_downloads(signal, false)
    }

    pub(super) fn filter_downloads(&mut self, signal: &Progress, skip: bool) -> io::Result<()> {
        let base = self.directory.as_deref().ok_or_else(input)?;
        let _guard = directory_guard(base)?;
        if !base.is_dir() || base.canonicalize()? != base {
            return Err(input());
        }
        #[cfg(windows)]
        {
            self.sheet.origin_supported = download::named_streams(&_guard)?;
        }
        let count = self.count();
        let exclusive = self.sheet.exclusive_dirs;
        let origin_supported = self.sheet.origin_supported;
        let mut kept: Option<Sheet> = None;
        let mut first_conflict = None;
        let mut reader = self.sheet.reader()?;
        let mut index = Index::new(count)?;
        let mut previous = String::new();
        let mut absent = String::new();
        for i in 0..count {
            signal.check()?;
            let row = read(&mut reader)?;
            let (o, mapped) = match &row {
                Step::Fetch(o, mapped) => (o, mapped.as_deref()),
                Step::SaveAs(o, name) if count == 1 => (o, Some(name.as_str())),
                _ => return Err(invalid()),
            };
            let source = o.key.strip_prefix(&self.prefix).ok_or_else(invalid)?;
            let target = mapped.unwrap_or(source);
            #[cfg(windows)]
            if base.as_os_str().len() + target.len() >= 32000 {
                return Err(input());
            }
            let mut parts = source.split_inclusive('/');
            let (mut name_len, mut key_len) = (0, 0);
            let mut path = base.to_owned();
            let mut collision = None;
            for part in target.split_inclusive('/') {
                let directory = part.ends_with('/');
                let name = part.trim_end_matches('/');
                let raw = parts.next().ok_or_else(invalid)?;
                key_len += raw.len();
                name_len += part.len();
                let relative = target[..name_len].trim_end_matches('/');
                let original = source[..key_len].trim_end_matches('/');
                path.push(name);
                if directory && previous.starts_with(&source[..key_len]) {
                    continue;
                }
                match index.insert(relative, original, directory) {
                    Err(e)
                        if skip
                            && e.kind() == io::ErrorKind::AlreadyExists
                            && e.raw_os_error().is_none() =>
                    {
                        collision = Some(e);
                        break;
                    }
                    result => result?,
                }
                // 只检查实际存在的祖先. 缺失目录下无需为每个子项访问磁盘或网络共享.
                if !absent.is_empty() && target.starts_with(&absent) {
                    continue;
                }
                match path.symlink_metadata() {
                    Ok(meta) => {
                        if skip || exclusive {
                            // 跳过整个重名目录, 不把远端内容混入本地目录. 遇到链接仍中止.
                            if !skip || crate::blocked(&meta) || meta.is_symlink() {
                                return Err(conflict(relative));
                            }
                            collision = Some(conflict(relative));
                            break;
                        }
                        if !directory
                            || !meta.is_dir()
                            || crate::blocked(&meta)
                            || meta.is_symlink()
                            || path.canonicalize()? != path
                        {
                            return Err(conflict(relative));
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        if directory {
                            absent.clear();
                            absent.push_str(&target[..name_len]);
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            if let Some(error) = collision {
                if kept.is_none() {
                    // 首次冲突才创建第二份清单. 回放此前已接受的行, 读取位置恢复到当前行之后.
                    let mut filtered = Sheet::new()?;
                    filtered.origin_supported = origin_supported;
                    reader.rewind()?;
                    for _ in 0..i {
                        signal.check()?;
                        filtered.push(&read(&mut reader)?, None)?;
                    }
                    read(&mut reader)?;
                    kept = Some(filtered);
                }
                let filtered = kept.as_mut().ok_or_else(invalid)?;
                filtered.skipped += 1;
                if filtered.skipped_sample.len() < 8 {
                    filtered.skipped_sample.push(row.label());
                }
                first_conflict.get_or_insert(error);
                continue;
            }
            if let Some(filtered) = kept.as_mut() {
                filtered.push(&row, None)?;
            }
            previous.clear();
            previous.push_str(source);
        }
        if let Some(mut filtered) = kept {
            if filtered.count == 0 {
                return Err(first_conflict.unwrap_or_else(invalid));
            }
            filtered.file.flush()?;
            self.sheet = filtered;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan(base: &Path, keys: &[&str]) -> Plan {
        let connection = Connection::new(
            BucketProfile {
                endpoint: "http://127.0.0.1:1".into(),
                bucket: "xfm-fixture".into(),
                region: "auto".into(),
                ..Default::default()
            },
            "test".into(),
            "test".into(),
            String::new(),
        )
        .unwrap();
        let mut sheet = Sheet::new().unwrap();
        for key in keys {
            let o = Object {
                rights: Default::default(),
                name: key.trim_end_matches('/').rsplit('/').next().unwrap().into(),
                key: format!("root/{key}"),
                etag: Some("\"test\"".into()),
                owner: connection.profile.id.clone(),
                size: 0,
                modified: None,
                folder: false,
            };
            sheet
                .push(&Step::Fetch(o, download::relative(key).unwrap()), None)
                .unwrap();
        }
        Plan {
            kind: Kind::Download,
            directory: Some(base.canonicalize().unwrap()),
            prefix: "root/".into(),
            connection,
            sheet,
            verified: None,
        }
    }

    #[test]
    fn incompatible_targets_stop_before_any_write() {
        let dir = tempfile::tempdir().unwrap();
        for keys in [
            ["A", "a"],
            ["A/f", "a/b"],
            ["x", "x/"],
            ["x/1", "x"],
            ["x", "X/2"],
            ["a/b/c", "a/b/C"],
        ] {
            let mut task = plan(dir.path(), &keys);
            assert_eq!(
                task.check_downloads(&Progress::default())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists,
                "{keys:?}"
            );
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        std::fs::create_dir(dir.path().join("A")).unwrap();
        std::fs::write(dir.path().join("A/x"), b"original").unwrap();
        for key in ["A", "A/x", "A/x/child"] {
            assert_eq!(
                plan(dir.path(), &["new/x", key])
                    .check_downloads(&Progress::default())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists
            );
        }
        assert!(!dir.path().join("new").exists());
        assert_eq!(std::fs::read(dir.path().join("A/x")).unwrap(), b"original");
    }

    #[test]
    fn retry_requires_unambiguous_root_and_preserves_plan_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let next = tempfile::tempdir().unwrap();
        let mut task = plan(dir.path(), &["batch/remaining.txt"]);
        task.sheet.exclusive_dirs = true;
        fs::create_dir(dir.path().join("batch")).unwrap();
        assert_eq!(
            task.retarget_download(dir.path(), &Progress::default())
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let cancelled = Progress::default();
        cancelled.cancel();
        assert!(task.retarget_download(next.path(), &cancelled).is_err());
        assert_eq!(
            task.directory(),
            Some(dir.path().canonicalize().unwrap().as_path())
        );
        task.retarget_download(next.path(), &Progress::default())
            .unwrap();
        assert_eq!(
            task.directory(),
            Some(next.path().canonicalize().unwrap().as_path())
        );
        assert_eq!(task.count(), 1);
        assert_eq!(next.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn skip_preserves_order_and_never_merges_directories() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("local")).unwrap();
        fs::write(dir.path().join("file"), b"original").unwrap();
        let mut task = plan(
            dir.path(),
            &[
                "first",
                "A/x",
                "a/y",
                "a/z",
                "A/y",
                "local/",
                "local/deep/x",
                "file",
                "file/y",
                "other",
                "other/x",
                "other/y",
                "Other",
                "OTHER",
                "last",
            ],
        );
        task.filter_downloads(&Progress::default(), true).unwrap();
        assert_eq!(task.skipped_count(), 10);
        assert_eq!(task.skipped_sample().len(), 8);
        assert_eq!(task.skipped_sample()[0], "root/a/y");
        assert_eq!(task.count(), 5);
        let mut r = task.sheet.reader().unwrap();
        for key in ["first", "A/x", "A/y", "other", "last"] {
            assert_eq!(read(&mut r).unwrap().label(), format!("root/{key}"));
        }
        assert_eq!(fs::read(dir.path().join("file")).unwrap(), b"original");
        assert_eq!(dir.path().join("local").read_dir().unwrap().count(), 0);
        let mut blocked = plan(dir.path(), &["local/a", "file"]);
        assert_eq!(
            blocked
                .filter_downloads(&Progress::default(), true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn optional_skip_and_single_save_as_check_target_and_meter() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("first"), b"old").unwrap();
        let mut task = plan(dir.path(), &["first", "second"]);
        let mut r = task.sheet.reader().unwrap();
        let Step::Fetch(mut first, _) = read(&mut r).unwrap() else {
            panic!()
        };
        let Step::Fetch(mut second, _) = read(&mut r).unwrap() else {
            panic!()
        };
        first.size = 15;
        second.size = 3;
        let m = Meter::default();
        let filtered = Plan::prepare_download(
            task.connection.clone(),
            task.prefix.clone(),
            vec![first.clone(), second],
            dir.path().to_owned(),
            &m,
        )
        .unwrap();
        assert_eq!(
            (filtered.count(), filtered.size(), filtered.skipped_count()),
            (1, 3, 1)
        );
        assert_eq!(m.stats(), (1, 3, 0, 0, false));
        let save_as = |s: &str| {
            Plan::prepare_save_as(
                task.connection.clone(),
                task.prefix.clone(),
                first.clone(),
                dir.path().join(s),
                &m,
            )
        };
        let saved = save_as("renamed.bin").unwrap();
        assert_eq!(saved.sample(), &["root/first -> renamed.bin"]);
        for s in ["first", "new/", ".."].into_iter().chain(
            ["bad:ads", "CON.txt", "new."]
                .into_iter()
                .filter(|_| cfg!(windows)),
        ) {
            assert!(save_as(s).is_err(), "{s}");
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn repeated_implicit_parents_are_allowed_and_cancellation_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut task = plan(dir.path(), &["a/", "a/b", "a/c", "d", "a/z/empty/"]);
        task.check_downloads(&Progress::default()).unwrap();
        let signal = Progress::default();
        signal.cancel();
        assert_eq!(
            task.check_downloads(&signal).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn mapped_names_are_visible_and_checked_against_real_remote_names() {
        let dir = tempfile::tempdir().unwrap();
        let name = download::local_name("PRN").unwrap();
        let mut task = plan(dir.path(), &["PRN/a.txt", "PRN/hello.jpg"]);
        task.check_downloads(&Progress::default()).unwrap();
        assert_eq!(task.mapped_count(), 2);
        assert!(task.sample()[0].contains(&format!(" -> {name}/a.txt")));
        let mut collision = plan(dir.path(), &["PRN/a.txt", &format!("{name}/other")]);
        assert_eq!(
            collision
                .check_downloads(&Progress::default())
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
    }

    #[test]
    #[ignore = "synthetic bounded disk index probe"]
    fn hundred_thousand_download_targets() {
        let mut idx = Index::new(100_000).unwrap();
        for i in 0..100_000 {
            let path = format!("fixture/path/{i:06}.jpg");
            idx.insert(&path, &path, false).unwrap();
        }
        assert_eq!(
            idx.insert("fixture/path/000000.JPG", "fixture/path/000000.JPG", false)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
