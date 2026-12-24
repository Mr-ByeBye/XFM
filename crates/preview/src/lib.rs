//! XFM 预览引擎. 不依赖 GPUI, 通过平台接口读取, 由调用方封装 BGRA 帧

pub mod album;
pub mod archive;
mod cache;
pub mod document;
pub mod embedded;
mod epub;
pub mod media;
pub mod media_info;
mod package;
pub mod reading;
pub use package::parse as read_office;

pub use package::supports as supports_package;
mod provider;
#[cfg(target_os = "macos")]
pub use provider::mac::{MacRenderer, mac_renderer};

pub use provider::icon::exact as icon_pixels;
#[cfg(test)]
mod switching;
pub mod table;

pub mod thumbnails;

pub use provider::{Output, PaneOptions, PdfPage, Provider, is_image};
use std::sync::Arc;
#[derive(Clone)]
pub enum StationSource {
    Path(xfm_platform::FileId),
    Clipboard(Arc<[u8]>),
}
