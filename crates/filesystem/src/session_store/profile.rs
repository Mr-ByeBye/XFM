//! Windows 配置选择和离线迁移. 检测阶段不创建目录, 显式覆盖目录不参与迁移.
use super::*;
use std::{
    os::windows::fs::MetadataExt,
    sync::{Arc, OnceLock},
};
use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
use xfm_core::tr;
use xfm_platform::FileOps;
const HISTORY: &str = "migration-backups";

#[derive(Clone, Default)]
pub struct Profile {
    pub root: PathBuf,
    pub target: Option<PathBuf>,
    pub portable: bool,
    // 仅从已解锁的设置窗口提交, 不从命令行或磁盘接受迁移指令.
    restart: Arc<OnceLock<(Session, bool)>>,
}

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn portable_present(path: &Path) -> bool {
    [PRIMARY, BACKUP, crate::app_lock::RECORD]
        .iter()
        .any(|name| exists(&path.join(name)).unwrap_or(true))
}

impl Profile {
    pub fn resolve(
        local: Option<PathBuf>,
        portable: Option<PathBuf>,
        explicit: Option<PathBuf>,
    ) -> Option<Self> {
        if let Some(root) = explicit {
            return Some(Self {
                root,
                ..Self::default()
            });
        }
        if let Some(path) = portable.as_ref().filter(|p| portable_present(p)) {
            Some(Self {
                root: path.clone(),
                target: local,
                portable: true,
                ..Self::default()
            })
        } else {
            Some(Self {
                root: local?,
                target: portable,
                ..Self::default()
            })
        }
    }

    pub fn request(&self, session: Session, existing: bool) -> bool {
        self.target.is_some() && self.restart.set((session, existing)).is_ok()
    }

    pub fn requested(&self) -> bool {
        self.restart.get().is_some()
    }

    pub fn after_shutdown(&self, ops: &dyn FileOps) -> Option<io::Result<()>> {
        let (expected, existing) = self.restart.get()?;
        Some(self.commit_with(ops, expected, *existing))
    }

    // UI 后台预检, 退出后重新检查并持锁. 已安排更新,次窗口或另一份受保护配置均禁止切换.
    pub fn inspect(&self) -> io::Result<bool> {
        let target = self.destination()?;
        let _locks = self.guard(target)?;
        let parent = target.parent().ok_or_else(invalid)?;
        let _stage = Builder::new().prefix(".xfm-check-").tempdir_in(parent)?;
        let _retire = Builder::new()
            .prefix(".xfm-check-")
            .tempdir_in(self.root.parent().ok_or_else(invalid)?)?;
        self.has_target_data(target)
    }

    fn has_target_data(&self, target: &Path) -> io::Result<bool> {
        if exists(target)? {
            for entry in fs::read_dir(target)? {
                if !self.portable || entry?.file_name() != HISTORY {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn destination(&self) -> io::Result<&Path> {
        let target = self.target.as_deref().ok_or_else(invalid)?;
        if target.starts_with(&self.root) || self.root.starts_with(target) {
            return Err(invalid());
        }
        // 通过别名或目录联接访问同一个位置也不能将目录移入自身.
        let physical = |p: &Path| -> io::Result<PathBuf> {
            Ok(fs::canonicalize(p.parent().ok_or_else(invalid)?)?
                .join(p.file_name().ok_or_else(invalid)?))
        };
        let (a, b) = (physical(target)?, physical(&self.root)?);
        if a.starts_with(&b) || b.starts_with(&a) {
            return Err(invalid());
        }
        Ok(target)
    }

    fn guard(&self, target: &Path) -> io::Result<Vec<File>> {
        if !self.portable && portable_present(target) {
            return Err(io::Error::other(tr("便携配置已变化, 请重启后再试")));
        }
        if exists(&target.join(crate::app_lock::RECORD))? {
            return Err(io::Error::other(tr("目标已有启动密码, 请先处理目标配置")));
        }
        let mut locks = Vec::new();
        for dir in [&self.root, target] {
            if !exists(dir)? {
                continue;
            }
            check_type(dir, true)?;
            if exists(&dir.join("updates/pending"))? {
                return Err(io::Error::other(tr("请先完成已安排的更新")));
            }
            // 不借迁移移动同名目录里的其他应用或个人文件.
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_str().ok_or_else(invalid)?;
                if name == "network" {
                    // 清单随旧配置归档, 不把任意同名目录当作可迁移的缓存
                    check_type(&entry.path(), true)?;
                    for cached in fs::read_dir(entry.path())? {
                        let cached = cached?;
                        let file = cached.file_name();
                        if !file
                            .to_str()
                            .and_then(|s| s.strip_suffix(".json"))
                            .is_some_and(|key| {
                                key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())
                            })
                        {
                            return Err(io::Error::other(format!(
                                "{} {}",
                                tr("配置目录含其他文件, 请先检查"),
                                cached.path().display()
                            )));
                        }
                        check_type(&cached.path(), false)?;
                    }
                    continue;
                }
                if name == HISTORY && (dir == target) == self.portable {
                    check_type(&entry.path(), true)?;
                    continue;
                }
                let folder = matches!(
                    name,
                    "search" | "lang" | "updates" | "thumbs-v1" | "diagnostics"
                );
                if !folder
                    && !matches!(
                        name,
                        PRIMARY
                            | BACKUP
                            | crate::app_lock::RECORD
                            | "windows.lock"
                            | "session.lock"
                    )
                    && !name.starts_with("session.damaged-")
                {
                    return Err(io::Error::other(format!(
                        "{} {}",
                        tr("配置目录含其他文件, 请先检查"),
                        entry.path().display()
                    )));
                }
                check_type(&entry.path(), folder)?;
            }
            if dir == target {
                for name in ["session.lock", "windows.lock"] {
                    let path = dir.join(name);
                    if exists(&path)? {
                        locks.push(exclusive(&path)?);
                    }
                }
            } else {
                locks.push(exclusive(&dir.join("windows.lock"))?);
            }
        }
        Ok(locks)
    }

    #[cfg(test)]
    fn commit(&self, expected: &Session, existing: bool) -> io::Result<()> {
        self.commit_with(&xfm_platform_windows::Windows, expected, existing)
    }

    fn commit_with(&self, ops: &dyn FileOps, expected: &Session, existing: bool) -> io::Result<()> {
        let target = self.destination()?;
        let _writer = exclusive(&self.root.join("session.lock"))?;
        let _locks = self.guard(target)?;
        if !existing && self.has_target_data(target)? {
            return Err(io::Error::other(tr("目标目录已变化, 请重试")));
        }
        let primary = self.root.join(PRIMARY);
        // 最后一次写盘失败,超时或退出期间被其他实例修改, 均不能切换.
        if read_bytes(&primary)?.as_deref() != Some(encode(expected)?.as_slice()) {
            return Err(io::Error::other(tr("会话尚未保存, 已停止迁移")));
        }
        let stage = Builder::new()
            .prefix(".xfm-stage-")
            .tempdir_in(target.parent().ok_or_else(invalid)?)?;
        for name in [PRIMARY, BACKUP, crate::app_lock::RECORD] {
            let file = self.root.join(name);
            if exists(&file)? {
                copy_verified(&file, &stage.path().join(name))?;
            }
        }
        let lang = self.root.join("lang");
        if exists(&lang)? {
            let out = stage.path().join("lang");
            fs::create_dir(&out)?;
            for entry in fs::read_dir(lang)? {
                let file = entry?;
                copy_verified(&file.path(), &out.join(file.file_name()))?;
            }
        }

        // 历史始终留在 LocalAppData, 双向切换时不把旧备份再嵌到下一份备份中.
        let (local, portable) = if self.portable {
            (target, self.root.as_path())
        } else {
            (self.root.as_path(), target)
        };
        if !exists(local)? {
            fs::create_dir(local)?;
        }
        check_type(local, true)?;
        let history = local.join(HISTORY);
        if !exists(&history)? {
            fs::create_dir(&history)?;
        }
        check_type(&history, true)?;
        let archive = history.join(chrono::Local::now().format("%Y%m%d-%H%M%S-%f").to_string());
        fs::create_dir(&archive)?;
        let user_backup = archive.join("user");
        let active = entries(local, true)?;
        if !active.is_empty() {
            fs::create_dir(&user_backup)?;
        }
        let incoming = entries(stage.path(), false)?;
        // Windows 不允许改名包含打开文件的目录. 启动互斥量仍由上层持有.
        drop(_locks);
        drop(_writer);
        let mut journal = Vec::new();
        let mut renamed = |from: &Path, to: &Path| -> io::Result<()> {
            relocate(from, to)?;
            journal.push((from.to_owned(), to.to_owned()));
            Ok(())
        };
        let mut archived_portable = false;
        let result = (|| {
            if !self.portable {
                if exists(portable)? {
                    archive_config(ops, portable, &archive)?;
                    archived_portable = true;
                }
                // 先发布完整的便携配置. 发生中断时启动选择仍能读到完整会话.
                renamed(stage.path(), portable)?;
            }
            for file in active {
                renamed(&local.join(&file), &user_backup.join(&file))?;
            }
            if self.portable {
                for file in incoming {
                    renamed(&stage.path().join(&file), &local.join(&file))?;
                }
                // 在新配置已就位后才移走原 config. 跨卷验证失败不会移除原件.
                archive_config(ops, portable, &archive)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            for (from, to) in journal.into_iter().rev() {
                relocate(&to, &from)?;
            }
            if archived_portable {
                archive_config(
                    ops,
                    &archive.join("config"),
                    portable.parent().ok_or_else(invalid)?,
                )?;
            }
            // 仅移除本次创建且仍为空的备份目录. 已发布的跨卷副本留作恢复.
            for path in [&user_backup, &archive] {
                if let Err(e) = fs::remove_dir(path)
                    && !matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                    )
                {
                    eprintln!("XFM migration: {e}");
                }
            }
            return Err(error);
        }
        if !self.portable {
            let _ = stage.keep();
        }
        Ok(())
    }
}

fn entries(root: &Path, skip_history: bool) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for item in fs::read_dir(root)? {
        let name = item?.file_name();
        if !skip_history || name != HISTORY {
            names.push(name);
        }
    }
    Ok(names)
}

// 复用文件管理器的移动语义: 同卷排他改名, 跨卷检查容量,内容,文件属性和来源标记,
// 验证已发布的整棵目录后才回收源. 禁止覆盖,合并或在回收失败时改为永久删除.
fn archive_config(ops: &dyn FileOps, from: &Path, parent: &Path) -> io::Result<()> {
    use crate::{Answer, Decision, MovePlan, Operation, TaskControl, execute};
    let plan = MovePlan::prepare(ops, vec![from.to_owned()], parent).map_err(io::Error::other)?;
    execute(ops, Operation::Move(plan), &TaskControl::default(), |_| {
        Answer::once(Decision::Cancel)
    })
    .map_err(io::Error::other)?;
    Ok(())
}

fn invalid() -> io::Error {
    io::Error::other(tr("配置路径重叠或包含链接, 已停止迁移"))
}

fn exclusive(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .map_err(|_| io::Error::other(tr("配置正在使用, 请关闭其他 XFM 窗口")))?;
    Ok(file)
}

fn check_type(path: &Path, dir: bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_attributes() & 0x400 != 0 || (if dir { !meta.is_dir() } else { !meta.is_file() }) {
        return Err(invalid());
    }
    Ok(())
}

fn copy_verified(from: &Path, to: &Path) -> io::Result<()> {
    check_type(from, false)?;
    let mut input = File::open(from)?;
    let mut output = File::create_new(to)?;
    io::copy(&mut input, &mut output)?;
    output.sync_all()?;
    drop(output);
    let mut a = io::BufReader::new(File::open(from)?);
    let mut b = io::BufReader::new(File::open(to)?);
    let mut buf = [0; 8192];
    let mut other = [0; 8192];
    loop {
        let n = a.read(&mut buf)?;
        b.read_exact(&mut other[..n])?;
        if buf[..n] != other[..n] || (n == 0 && b.read(&mut other)? != 0) {
            return Err(io::Error::other(tr("配置校验失败")));
        }
        if n == 0 {
            return Ok(());
        }
    }
}

fn relocate(from: &Path, to: &Path) -> io::Result<()> {
    // SAFETY: 仅在同卷内改名, UTF-16 缓冲区在调用期间有效. MoveFileW 不覆盖已存在的目标.
    unsafe { MoveFileW(&HSTRING::from(from), &HSTRING::from(to)) }.map_err(io::Error::other)
}

#[cfg(test)]
mod tests;
