mod entry;
pub mod i18n;
pub use i18n::tr;
mod filtering;
pub mod menu_apps;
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

/// 只读 OOXML 预览复用同族解析器, 扩展名已经由调用处转成小写
pub fn office_family(ext: &str) -> Option<&'static str> {
    match ext {
        "docx" | "dotx" | "docm" | "dotm" => Some("docx"),
        "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm" => Some("pptx"),
        "xlsx" | "xlsm" | "xltx" | "xltm" => Some("xlsx"),
        _ => None,
    }
}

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
