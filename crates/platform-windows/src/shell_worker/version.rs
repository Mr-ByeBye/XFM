//! 在已有隔离进程中读取本地程序版本资源, 不加载目标程序执行.
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{
    Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
    core::PCWSTR,
};

fn value(data: &[u8], key: &str, text: bool) -> Option<Vec<u16>> {
    let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
    let mut result = std::ptr::null_mut();
    let mut len = 0;
    // 查询结果指向 data 内部. 校验长度和偏移后只从原缓冲区取值, 不解引用返回指针.
    unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(key.as_ptr()),
            &mut result,
            &mut len,
        )
        .ok()
        .ok()?
    }
    let offset = (result as usize).checked_sub(data.as_ptr() as usize)?;
    let size = (len as usize).checked_mul(if text { 2 } else { 1 })?;
    Some(
        data.get(offset..offset.checked_add(size)?)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect(),
    )
}

pub(super) fn read(path: &Path) -> Option<[String; 4]> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // 路径缓冲区带终止符, 调用期间不移动. 分配大小由系统查询并设置上限.
    let len = unsafe { GetFileVersionInfoSizeW(PCWSTR(name.as_ptr()), None) };
    if len == 0 || len > 8 * 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u8; len as usize];
    unsafe { GetFileVersionInfoW(PCWSTR(name.as_ptr()), None, len, data.as_mut_ptr().cast()).ok()? }
    let mut langs = value(&data, r"\VarFileInfo\Translation", false).unwrap_or_default();
    langs.truncate(32);
    langs.extend([0x409, 1200, 0x409, 1252]);
    Some(
        [
            "ProductName",
            "FileVersion",
            "CompanyName",
            "FileDescription",
        ]
        .map(|field| {
            langs
                .as_chunks::<2>()
                .0
                .iter()
                .find_map(|lang| {
                    let key = format!(r"\StringFileInfo\{:04x}{:04x}\{}", lang[0], lang[1], field);
                    let units = value(&data, &key, true)?;
                    let s = String::from_utf16_lossy(&units);
                    let s = s.trim_end_matches('\0').trim();
                    (!s.is_empty()).then(|| s.chars().take(1024).collect())
                })
                .unwrap_or_default()
        }),
    )
}
