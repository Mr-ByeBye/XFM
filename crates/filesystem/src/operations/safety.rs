use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

use xfm_platform::{FileId, FileNameRules, FileOps, FileStamp, ObjectKind};

use super::error::{At, OperationError, Result};

pub fn validate_component(name: &OsStr) -> io::Result<()> {
    validate_with_rules(name, FileNameRules::NATIVE)
}

fn disallowed(byte: u8, rules: FileNameRules) -> bool {
    matches!(byte, 0 | b'/')
        || (rules != FileNameRules::Posix && (byte < 32 || b"<>:\"\\|?*".contains(&byte)))
}

pub(super) fn validate_with_rules(name: &OsStr, rules: FileNameRules) -> io::Result<()> {
    let bytes = name.as_encoded_bytes();
    if matches!(bytes, b"" | b"." | b"..") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            xfm_core::tr("请输入有效的名称"),
        ));
    }
    if bytes.iter().any(|byte| disallowed(*byte, rules)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            xfm_core::tr("名称包含目标文件系统不支持的字符"),
        ));
    }
    if rules == FileNameRules::Win32 {
        if matches!(bytes.last(), Some(b' ' | b'.')) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                xfm_core::tr("名称不能以空格或句点结尾"),
            ));
        }
        let text = name.to_string_lossy();
        if FileNameRules::reserved_device(&text) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                xfm_core::tr("名称是 Windows 保留的设备名"),
            ));
        }
    }
    Ok(())
}

pub fn rename_component(
    stem: &OsStr,
    extension: Option<&OsStr>,
    rules: FileNameRules,
    clean: bool,
) -> io::Result<std::ffi::OsString> {
    let text = stem.to_str();
    let mut name = if clean && let Some(text) = text {
        let text: String = text
            .chars()
            .filter(|value| !value.is_ascii() || !disallowed(*value as u8, rules))
            .collect();
        if rules == FileNameRules::Win32
            && extension.is_none()
            && !matches!(text.as_str(), "." | "..")
        {
            text.trim_end_matches([' ', '.']).into()
        } else {
            text.into()
        }
    } else {
        stem.to_owned()
    };
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            xfm_core::tr("名称不能为空"),
        ));
    }
    if let Some(extension) = extension {
        name.push(".");
        name.push(extension);
    }
    validate_with_rules(&name, rules)?;
    Ok(name)
}

pub(super) struct CheckedDirectory {
    pub path: PathBuf,
    pub(super) id: FileId,
}

impl CheckedDirectory {
    pub fn resolve(ops: &dyn FileOps, path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(OperationError::at(
                xfm_core::tr("目录路径必须为绝对路径"),
                path,
                io::ErrorKind::InvalidInput.into(),
            ));
        }
        let path = fs::canonicalize(path).at(xfm_core::tr("无法解析目录"), path)?;
        Self::existing(ops, path)
    }

    pub fn existing(ops: &dyn FileOps, path: PathBuf) -> Result<Self> {
        let info = ops.inspect(&path).at(xfm_core::tr("无法读取目录"), &path)?;
        if info.stamp.kind != ObjectKind::Directory {
            return Err(OperationError::at(
                xfm_core::tr("目标必须是实际目录"),
                &path,
                io::ErrorKind::NotADirectory.into(),
            ));
        }
        Ok(Self {
            path,
            id: info.stamp.id,
        })
    }

    pub fn check(&self, ops: &dyn FileOps) -> Result<()> {
        let now = ops
            .inspect(&self.path)
            .at(xfm_core::tr("目标目录已改变"), &self.path)?;
        if now.stamp.kind != ObjectKind::Directory || now.stamp.id != self.id {
            return Err(changed(xfm_core::tr("目标目录已改变"), &self.path));
        }
        Ok(())
    }

    pub fn reject_subtree(
        &self,
        ops: &dyn FileOps,
        source: FileStamp,
        source_path: &Path,
    ) -> Result<()> {
        if source.kind == ObjectKind::Directory {
            for ancestor in self.path.ancestors() {
                if ops
                    .inspect(ancestor)
                    .at(xfm_core::tr("无法确认目标目录边界"), ancestor)?
                    .stamp
                    .id
                    == source.id
                {
                    return Err(OperationError::at(
                        xfm_core::tr("不能将目录复制到自身或子目录"),
                        source_path,
                        io::ErrorKind::InvalidInput.into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(super) fn checked_source(ops: &dyn FileOps, path: &Path) -> Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| {
        OperationError::at(
            xfm_core::tr("不能操作磁盘根目录"),
            path,
            io::ErrorKind::InvalidInput.into(),
        )
    })?;
    let parent = path.parent().unwrap_or(Path::new(""));
    Ok(CheckedDirectory::resolve(ops, parent)?.path.join(name))
}

pub(super) fn changed(action: &'static str, path: &Path) -> OperationError {
    OperationError::at(
        action,
        path,
        io::Error::other(xfm_core::tr("对象在操作期间发生变化")),
    )
}

pub(super) fn optional_stamp(ops: &dyn FileOps, path: &Path) -> Result<Option<FileStamp>> {
    match ops.inspect(path) {
        Ok(info) => Ok(Some(info.stamp)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(OperationError::at(
            xfm_core::tr("无法读取目标属性"),
            path,
            error,
        )),
    }
}

pub(super) fn same_data(a: FileStamp, b: FileStamp) -> bool {
    a.id == b.id
        && a.kind == b.kind
        && a.bytes == b.bytes
        && a.modified == b.modified
        && a.attributes == b.attributes
}
