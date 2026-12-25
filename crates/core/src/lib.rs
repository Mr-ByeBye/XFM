mod entry;
pub mod i18n;
pub use i18n::tr;
mod filtering;
mod navigation;
pub mod rename;
mod selection;
mod session;
mod sorting;

pub use entry::*;
pub use filtering::*;
pub use navigation::*;
pub use selection::*;
pub use session::*;
pub use sorting::*;
mod fields;
pub use fields::*;

/// 文件列表和归档清单采用相同的二进制单位
pub fn format_size(bytes: u64) -> String {
    let mut text = String::new();
    write_size(&mut text, bytes);
    text
}

pub fn write_size(out: &mut String, bytes: u64) {
    use std::fmt::Write;
    if bytes < 1024 {
        let _ = write!(out, "{bytes} B");
        return;
    }
    let mut value = bytes as f64 / 1024.;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB"] {
        if value < 1024. || unit == "PiB" {
            let _ = write!(out, "{value:.1} {unit}");
            return;
        }
        value /= 1024.;
    }
}
