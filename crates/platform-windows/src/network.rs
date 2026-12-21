//! 显式访问指定服务器, 不扫描网络. 所有调用均在后台运行
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows::{
    Win32::{
        NetworkManagement::NetManagement::NetApiBufferFree,
        Storage::FileSystem::{
            FindClose, FindFirstFileW, NetShareEnum, SHARE_INFO_1, WIN32_FIND_DATAW,
        },
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{HSTRING, s, w},
};
use xfm_platform::CloudStatus;

fn public_folder(name: &str, kind: u32) -> bool {
    kind & 0x8000_00ff == 0
        && !name.is_empty()
        && !name.ends_with('$')
        && !matches!(name, "." | "..")
        && !name.contains(['\\', '/', ':', '\0'])
}

pub(super) fn shares(host: &str) -> io::Result<Vec<PathBuf>> {
    if host.is_empty()
        || host.len() > 255
        || host.split('.').any(str::is_empty)
        || !host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let root = format!(r"\\{host}");
    let server = HSTRING::from(&root);
    let mut rows = Vec::new();
    let mut resume = 0;
    for _ in 0..64 {
        let mut buf = std::ptr::null_mut();
        let (mut count, mut total) = (0, 0);
        // Level 1 返回 SHARE_INFO_1 数组, 名称由系统缓冲区所有, 复制后统一释放
        let code = unsafe {
            NetShareEnum(
                &server,
                1,
                &mut buf,
                65536,
                &mut count,
                &mut total,
                Some(&mut resume),
            )
        };
        if !buf.is_null() {
            // SAFETY: 成功和 ERROR_MORE_DATA 时 count 个记录有效, 字符串不跨越释放点
            unsafe {
                if code == 0 || code == 234 {
                    for i in 0..count as usize {
                        let item = &*buf.cast::<SHARE_INFO_1>().add(i);
                        if !item.shi1_netname.is_null()
                            && let Ok(name) = item.shi1_netname.to_string()
                            && public_folder(&name, item.shi1_type.0)
                        {
                            rows.push(PathBuf::from(format!(r"{root}\{name}\")));
                        }
                    }
                }
                NetApiBufferFree(Some(buf.cast()));
            }
        }
        if code == 0 {
            rows.sort_unstable();
            rows.dedup();
            return Ok(rows);
        }
        if code != 234 || count == 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
    }
    Err(io::ErrorKind::FileTooLarge.into())
}

fn classify(state: u32, attr: u32) -> Option<CloudStatus> {
    use CloudStatus::*;
    if state == u32::MAX || state & 1 == 0 {
        return None;
    }
    Some(if state & 8 == 0 {
        NotSynced
    } else if state & 0x10 != 0 {
        if attr & 0x1000 != 0 {
            OnlineOnly
        } else {
            Partial
        }
    } else if attr & 0x80000 != 0 {
        Pinned
    } else {
        Synced
    })
}

pub(super) fn cloud(path: &Path) -> Option<CloudStatus> {
    type State = unsafe extern "system" fn(u32, u32) -> u32;
    static API: OnceLock<Option<State>> = OnceLock::new();
    // 旧版 Windows 可能没有 Cloud Files API. 仅加载系统目录中的模块,
    // 模块引用保持到进程结束, 函数签名与 CfGetPlaceholderStateFromAttributeTag 一致
    let state = (*API.get_or_init(|| unsafe {
        let dll = LoadLibraryExW(w!("cldapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let proc = GetProcAddress(dll, s!("CfGetPlaceholderStateFromAttributeTag"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            State,
        >(proc))
    }))?;
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: 仅读取当前可见项的属性和重解析标记, 不打开内容流, 不跟随链接
    unsafe {
        let handle = FindFirstFileW(&HSTRING::from(path.as_os_str()), &mut data).ok()?;
        let _ = FindClose(handle);
        classify(
            state(data.dwFileAttributes, data.dwReserved0),
            data.dwFileAttributes,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_regular_file_shares_are_offered() {
        assert!(public_folder("项目 文件", 0));
        for name in ["..", "C$", "ADMIN$", "a/b", "a:b"] {
            assert!(!public_folder(name, 0))
        }
        assert!(!public_folder("printer", 1));
        assert!(!public_folder("ipc", 3));
        assert!(!public_folder("special", 0x80000000));
        assert!(shares(r"a\b").is_err());
    }
    #[test]
    fn placeholders_need_an_authoritative_sync_flag() {
        assert_eq!(classify(0, 0x1000), None);
        assert_eq!(classify(u32::MAX, 0), None);
        assert_eq!(classify(1, 0), Some(CloudStatus::NotSynced));
        assert_eq!(classify(9, 0x80000), Some(CloudStatus::Pinned));
        assert_eq!(classify(9, 0), Some(CloudStatus::Synced));
        assert_eq!(classify(25, 0x1000), Some(CloudStatus::OnlineOnly));
        assert_eq!(classify(25, 0), Some(CloudStatus::Partial));
    }
}
