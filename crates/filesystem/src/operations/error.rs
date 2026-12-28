use std::{
    error::Error,
    fmt, io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct OperationError {
    pub action: &'static str,
    pub path: PathBuf,
    pub reason: io::Error,
    pub recovery: Option<PathBuf>,
    cancelled: bool,
}

impl OperationError {
    pub fn at(action: &'static str, path: &Path, reason: io::Error) -> Self {
        Self {
            action,
            path: path.to_path_buf(),
            reason,
            recovery: None,
            cancelled: false,
        }
    }

    pub fn kind(&self) -> io::ErrorKind {
        self.reason.kind()
    }

    pub fn cancelled(path: &Path) -> Self {
        Self {
            cancelled: true,
            ..Self::at(
                xfm_core::tr("已取消"),
                path,
                io::ErrorKind::Interrupted.into(),
            )
        }
    }

    // 不能用本地化文案判断取消, 也不能把系统中断当成用户主动取消
    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    pub(super) fn after_move_commit(mut self, target: &Path) -> Self {
        if self.cancelled {
            self.cancelled = false;
            self.action = xfm_core::tr("移动已取消, 目标已提交并保留源项目, 请检查两处");
            self.path = target.to_owned();
        }
        self
    }

    pub fn in_use(&self) -> bool {
        // std::fs 返回 Win32 错误, windows-rs 的 MoveFileExW 返回对应 HRESULT
        (cfg!(windows)
            && matches!(
                self.reason.raw_os_error(),
                Some(32 | 33 | -2147024864 | -2147024863)
            ))
            || self.kind() == io::ErrorKind::ResourceBusy
    }

    pub fn access_denied(&self) -> bool {
        self.kind() == io::ErrorKind::PermissionDenied
            || (cfg!(windows) && self.reason.raw_os_error() == Some(-2147024891))
    }
}

// 仅为界面格式化盘符与 UNC 前缀. 真实操作和恢复凭据始终使用原路径
pub fn operation_display_path(path: &Path) -> std::borrow::Cow<'_, str> {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        if let Some(unc) = rest.strip_prefix(r"UNC\") {
            return format!(r"\\{unc}").into();
        }
        if matches!(rest.as_bytes(), [d, b':', b'\\', ..] if d.is_ascii_alphabetic()) {
            return rest.to_owned().into();
        }
    }
    text
}

#[cfg(windows)]
#[test]
fn display_keeps_device_names_and_only_unwraps_disk_and_unc() {
    for (raw, view) in [
        (r"\\?\D:\Temp\Bandizip", r"D:\Temp\Bandizip"),
        (r"\\?\UNC\server\share\file", r"\\server\share\file"),
        (r"\\?\Volume{test}\file", r"\\?\Volume{test}\file"),
    ] {
        let err = OperationError::at("remove", Path::new(raw), io::Error::from_raw_os_error(5));
        assert!(err.to_string().contains(&format!("[{view}]")));
        assert_eq!(err.path, Path::new(raw));
    }
}

impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} [{}]: {}",
            self.action,
            operation_display_path(&self.path),
            self.reason
        )?;
        if let Some(recovery) = &self.recovery {
            write!(
                f,
                " ({})",
                xfm_core::i18n::render(
                    "原有数据保留于 {}",
                    &[operation_display_path(recovery).into_owned()]
                )
            )?;
        }
        Ok(())
    }
}

impl Error for OperationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.reason)
    }
}

#[test]
fn cancellation_is_independent_of_display_language_and_commit_state() {
    let path = Path::new("source");
    let mut cancelled = OperationError::cancelled(path);
    cancelled.action = "Canceled";
    assert!(cancelled.is_cancelled());
    assert!(
        !cancelled
            .after_move_commit(Path::new("target"))
            .is_cancelled()
    );
    assert!(!OperationError::at("已取消", path, io::ErrorKind::Interrupted.into()).is_cancelled());
}

#[cfg(windows)]
#[test]
fn sharing_violations_and_permission_errors_are_distinct() {
    for code in [32, 33, -2147024864, -2147024863, 5, -2147024891] {
        let err = OperationError::at(
            "test",
            Path::new("item"),
            io::Error::from_raw_os_error(code),
        );
        assert_eq!(err.in_use(), !matches!(code, 5 | -2147024891));
        if !err.in_use() {
            assert!(err.access_denied());
        }
    }
}

pub type Result<T> = std::result::Result<T, OperationError>;

pub trait At<T> {
    fn at(self, action: &'static str, path: &Path) -> Result<T>;
}

impl<T> At<T> for io::Result<T> {
    fn at(self, action: &'static str, path: &Path) -> Result<T> {
        self.map_err(|error| OperationError::at(action, path, error))
    }
}
