//! 映射盘和 UNC 共用一套网络读取策略. 未获授权时仅使用已有的列表信息.
use super::*;
use std::{path::Component, time::Instant};
use xfm_core::NetworkMode;
use xfm_platform::ObjectKind;

#[cfg(test)]
mod tests;

const MIB: usize = 1024 * 1024;

/// 自动加载限制与具体解析器的硬上限分别判断. 后者即使手动加载也不能放宽.
fn format_limit(ext: &str) -> (usize, &'static str) {
    if document::supports(ext) {
        (2 * MIB, tr("无法读取或文本超过 2 MiB"))
    } else if ext == "svg" {
        (2 * MIB, tr("SVG 预览上限为 2 MiB"))
    } else if ext == "epub" {
        (32 * MIB, tr("网络 EPUB 预览上限为 32 MiB"))
    } else if supported(ext) {
        (32 * MIB, tr("网络图片预览上限为 32 MiB"))
    } else if ext == "pdf" {
        (
            128 * MIB,
            tr("无法读取 PDF, 可能已加密, 损坏或超过 128 MiB"),
        )
    } else if matches!(ext, "docx" | "xlsx" | "pptx") {
        (
            32 * MIB,
            tr("无法读取目录或文档, 文件可能已加密, 损坏或超出预览限制"),
        )
    } else {
        // 压缩包只读取有独立限额的目录, 不读取成员正文.
        (usize::MAX, "")
    }
}

fn permitted_size(bytes: u64, ext: &str, limit: usize) -> Result<(), Hold> {
    let (hard, message) = format_limit(ext);
    if bytes > hard as u64 {
        return Err(Hold::Info(message));
    }
    if bytes > limit as u64 {
        return Err(Hold::Manual(tr("超过网络自动预览大小上限")));
    }
    Ok(())
}

fn policy(entry: &Entry, ext: &str, options: NetworkOptions, manual: bool) -> Result<usize, Hold> {
    let common = ext == "epub" || supported(ext) || document::supports(ext) || ext == "pdf";
    let other = crate::package::supports(ext) || matches!(ext, "7z" | "rar");
    if entry.kind != Kind::File || !(common || other) {
        // 网络目录,可执行文件,音视频和未支持的格式一律不主动探测.
        return Err(Hold::Info(tr("网络位置, 仅显示已有属性")));
    }
    if manual {
        return Ok(usize::MAX);
    }
    let limit = (options.limit_mib.min(128) as usize) * MIB;
    if let Some(bytes) = entry.size {
        permitted_size(bytes, ext, usize::MAX)?;
    }
    match options.mode {
        NetworkMode::Off => return Err(Hold::Manual(tr("网络位置, 仅显示已有属性"))),
        NetworkMode::Common if !common => return Err(Hold::Manual(tr("此类型未启用网络自动预览"))),
        _ => {}
    }
    let bytes = entry
        .size
        .ok_or_else(|| Hold::Manual(tr("文件大小未知, 未自动加载")))?;
    permitted_size(bytes, ext, limit)?;
    Ok(limit)
}

pub(super) fn authorize(
    platform: &dyn Platform,
    entry: &Entry,
    ext: &str,
    options: NetworkOptions,
    manual: bool,
    on_network: impl FnOnce(),
    cancel: impl Fn() -> bool,
) -> Result<Plan, Hold> {
    let stream = manual && entry.kind == Kind::File && crate::media::playback_mime(ext).is_some();
    let limit = if stream {
        usize::MAX
    } else {
        policy(entry, ext, options, manual)?
    };
    on_network();
    // 在可替换,有限的后台工作线程等待, 不为每次划过一行创建定时线程.
    if !manual {
        let wait = Duration::from_millis(u64::from(options.delay_ms.min(800)));
        let start = Instant::now();
        while let Some(remaining) = wait.checked_sub(start.elapsed()) {
            if cancel() {
                return Err(Hold::Cancelled);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(12)));
        }
    }
    // 摘要检查对网络位置只判断根, 现在才逐级检查链接或未下载的占位项目.
    let mut current = std::path::PathBuf::new();
    for part in entry.path.components() {
        current.push(part);
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        if cancel() {
            return Err(Hold::Cancelled);
        }
        match platform.preview_access(&current) {
            PreviewAccess::Network => {}
            #[cfg(target_os = "macos")]
            PreviewAccess::Local if current != entry.path => {}
            PreviewAccess::Placeholder => return Err(Hold::Info(tr("云端占位文件, 未下载内容"))),
            PreviewAccess::Link => return Err(Hold::Info(tr("链接, 未访问目标"))),
            PreviewAccess::Unavailable | PreviewAccess::Local => return Err(unavailable()),
        }
    }
    if cancel() {
        return Err(Hold::Cancelled);
    }
    // 文件可能在列表生成后变大或被替换. 先核对真实属性, 再把身份和上限
    // 传给普通文件读取器, 在打开的句柄上继续检查. PDF 和压缩包有独立读取器.
    let ops = platform.file_ops().ok_or_else(unavailable)?;
    let stamp = ops.inspect(&entry.path).map_err(|_| unavailable())?.stamp;
    if stamp.kind != ObjectKind::File || !platform.preview_attributes_allowed(stamp.attributes) {
        return Err(unavailable());
    }
    if !stream {
        permitted_size(stamp.bytes, ext, limit)?;
    }
    Ok(Plan {
        access: PreviewAccess::Network,
        limit,
        source: Some(stamp.id),
    })
}

fn unavailable() -> Hold {
    Hold::Info(tr("网络位置不可用或无权访问"))
}
