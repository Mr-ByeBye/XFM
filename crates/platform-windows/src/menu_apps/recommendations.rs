//! 枚举 Windows 打开方式, 区分系统推荐与其他关联应用. 不解析注册表命令, 不启动程序或更改默认关联
use super::discovery::candidate;
use std::{io, path::PathBuf};
use windows::{
    Win32::{
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
            CoUninitialize,
        },
        UI::Shell::{ASSOC_FILTER_NONE, SHAssocEnumHandlers},
    },
    core::{HSTRING, Interface, PWSTR},
};
use xfm_platform::MenuRecommendation;

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // 仅在本次查询的同一 STA 上构造及释放, 此时枚举器和处理器均已释放
        unsafe { CoUninitialize() }
    }
}

fn take_name(value: windows::core::Result<PWSTR>) -> Option<String> {
    let ptr = value.ok()?;
    if ptr.is_null() {
        return None;
    }
    // IAssocHandler 成功返回以空字符结束的 COM 分配字符串, 复制后无论解码是否成功均归还
    let s = unsafe {
        let value = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast()));
        value
    }
    .ok()?;
    (!s.is_empty() && !s.chars().any(char::is_control)).then_some(s)
}

pub(crate) fn recommended(extension: &str) -> io::Result<Vec<MenuRecommendation>> {
    if extension.is_empty()
        || extension.len() > 64
        || !extension
            .chars()
            .all(|c| c.is_alphanumeric() || "_-+".contains(c))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut found = Vec::new();
    let suffix = HSTRING::from(format!(".{extension}"));
    // 调用者在一次性后台线程查询. 不跨线程传递 COM 对象, 所有缓冲区都活到同步调用结束
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(io::Error::other)?;
        let _apartment = Apartment;
        let handlers = SHAssocEnumHandlers(&suffix, ASSOC_FILTER_NONE).map_err(io::Error::other)?;
        for _ in 0..64 {
            let mut item = [None];
            let mut count = 0;
            handlers
                .Next(&mut item, Some(&mut count))
                .map_err(io::Error::other)?;
            let Some(handler) = item[0].take().filter(|_| count == 1) else {
                break;
            };
            let path = take_name(handler.GetName())
                .map(PathBuf::from)
                .filter(|p| candidate(p));
            let Some(name) = take_name(handler.GetUIName())
                .or_else(|| path.as_deref()?.file_stem()?.to_str().map(String::from))
            else {
                continue;
            };
            // windows 的安全包装将 S_FALSE 也映射为 Ok(()), 此处需要区分系统明确推荐的 S_OK
            // handler 在本次调用期间持有 COM 引用, 在枚举线程内同步读取 HRESULT
            let recommended = (handler.vtable().IsRecommended)(handler.as_raw())
                == windows::Win32::Foundation::S_OK;
            if recommended || path.is_some() {
                found.push(MenuRecommendation {
                    name,
                    path,
                    recommended,
                });
            }
        }
    }
    found.sort_by_key(|v| !v.recommended);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_plain_extension_reaches_shell() {
        for s in [
            "",
            ".png",
            "txt|cmd",
            r"\\server\app",
            "jpg png",
            "*",
            "data\0file",
        ] {
            assert!(matches!(recommended(s),Err(e) if e.kind()==io::ErrorKind::InvalidInput));
        }
    }
}
