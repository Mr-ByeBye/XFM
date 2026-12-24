use objc2::{
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use std::{
    ffi::CString,
    fs, io,
    mem::MaybeUninit,
    os::{macos::fs::MetadataExt, unix::ffi::OsStrExt},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use xfm_platform::{MacPreviewView, PreviewAccess};

#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}

struct EmbeddedPreview(Retained<NSView>);
impl MacPreviewView for EmbeddedPreview {
    fn place(&self, x: f64, y: f64, width: f64, height: f64, hidden: bool) {
        // SAFETY: 仅在 AppKit 主线程布局时访问, self 持有子视图, 父视图由返回值保活.
        let Some(parent) = (unsafe { self.0.superview() }) else {
            return;
        };
        let bounds = parent.bounds();
        let mut frame = bounds;
        frame.origin.x += x;
        frame.origin.y += if parent.isFlipped() {
            y
        } else {
            bounds.size.height - y - height
        };
        frame.size.width = width.max(0.);
        frame.size.height = height.max(0.);
        if self.0.frame() != frame {
            self.0.setFrame(frame);
        }
        let hide = hidden || width <= 0. || height <= 0.;
        if self.0.isHidden() != hide {
            self.0.setHidden(hide);
        }
    }
}
impl Drop for EmbeddedPreview {
    fn drop(&mut self) {
        // 仅在主线程持有和释放, QLPreviewView 在切换项目和销毁窗口时都要关闭
        unsafe {
            let _: () = msg_send![&*self.0, close];
        }
        self.0.removeFromSuperview();
    }
}

pub(super) fn embed(
    parent: &NSView,
    path: &Path,
    footer: f64,
) -> io::Result<Box<dyn MacPreviewView>> {
    let unavailable = || io::Error::other(xfm_core::tr("无法创建 Quick Look 视图"));
    let class = AnyClass::get(c"QLPreviewView").ok_or_else(unavailable)?;
    let url = super::file_url(path, false)?;
    let mut frame = parent.bounds();
    frame.size.height = (frame.size.height - footer).max(0.);
    if !parent.isFlipped() {
        frame.origin.y += footer;
    }
    // QLPreviewView 是 NSView 子类. 初始化和设置 NSURL 均在主线程, 子视图独立持有预览项
    let view = unsafe {
        let alloc: Allocated<AnyObject> = msg_send![class, alloc];
        let result: Option<Retained<AnyObject>> = msg_send![alloc, initWithFrame: frame];
        let view = Retained::cast_unchecked::<NSView>(result.ok_or_else(unavailable)?);
        let _: () = msg_send![&*view, setShouldCloseWithWindow: false];
        let _: () = msg_send![&*view, setPreviewItem: &*url];
        view
    };
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    // 等待 GPUI 首次布局, 避免固定窗格的原生视图短暂覆盖整个主窗口.
    view.setHidden(true);
    parent.addSubview(&view);
    Ok(Box::new(EmbeddedPreview(view)))
}

// Darwin sys/stat.h, 文件仅有元数据时不要通过打开内容触发下载
const SF_DATALESS: u32 = 0x4000_0000;

pub(super) fn entry_access(path: &Path) -> PreviewAccess {
    classify(path, true)
}

// 逐级排除链接和未下载的占位项, 到达网络挂载点即停止深入.
pub(super) fn checked_access(path: &Path) -> PreviewAccess {
    if !path.is_absolute() {
        return PreviewAccess::Unavailable;
    }
    let mut p = std::path::PathBuf::new();
    for c in path.components() {
        if matches!(c, std::path::Component::ParentDir) {
            return PreviewAccess::Unavailable;
        }
        p.push(c);
        let scope = classify(&p, true);
        if scope != PreviewAccess::Local {
            return scope;
        }
    }
    PreviewAccess::Local
}
fn classify(path: &Path, directory: bool) -> PreviewAccess {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return PreviewAccess::Unavailable;
    };
    if meta.is_symlink() {
        return PreviewAccess::Link;
    }
    if !(meta.is_file() || directory && meta.is_dir()) {
        return PreviewAccess::Unavailable;
    }
    if meta.st_flags() & SF_DATALESS != 0
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(std::ffi::OsStr::new("icloud")))
    {
        return PreviewAccess::Placeholder;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return PreviewAccess::Unavailable;
    };
    let mut info = MaybeUninit::<libc::statfs>::uninit();
    // 在预览工作线程查询卷类型, 路径在调用期间有效, 仅读取成功返回的结构
    if unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return PreviewAccess::Unavailable;
    }
    if unsafe { info.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0 {
        PreviewAccess::Network
    } else {
        PreviewAccess::Local
    }
}

pub(super) fn quick_look(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
    started: &dyn Fn(),
) -> io::Result<()> {
    if !path.is_absolute()
        || classify(path, xfm_core::has_iwork_extension(path)) != PreviewAccess::Local
    {
        return Err(io::Error::other(xfm_core::tr(
            "文件不可用, 是链接或尚未下载",
        )));
    }
    if cancelled() {
        return Ok(());
    }
    // 只启动系统预览工具, 路径作为单个参数传递, 仅管理本次启动的子进程
    let mut child = Command::new("/usr/bin/qlmanage")
        .arg("-p")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    started();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(io::Error::other(xfm_core::tr("系统无法预览该文件"))),
            Ok(None) if !cancelled() => std::thread::sleep(Duration::from_millis(100)),
            result => {
                let _ = child.kill();
                child.wait()?;
                return result.map(|_| ());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_launch_for_relative_path() {
        let started = std::cell::Cell::new(false);
        assert!(quick_look(Path::new("-p"), &|| false, &|| started.set(true)).is_err());
        assert!(!started.get());
    }
}
