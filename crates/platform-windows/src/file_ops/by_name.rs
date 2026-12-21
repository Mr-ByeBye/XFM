//! Windows 11 本地普通文件和目录的批量快照.一次查询返回文件 ID,卷,大小和变更时间.
//! 没有可用接口或无法确定对象类型时, 由调用者按原方式打开句柄.
use super::*;
use std::{
    sync::OnceLock,
    time::{Duration, UNIX_EPOCH},
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

// 对应 Windows SDK 26100 winnt.h 的 FILE_STAT_BASIC_INFORMATION.
// 当前锁定的 windows-rs 尚未提供这组 winbase.h 定义.
#[repr(C)]
#[derive(Default)]
struct Stat {
    file_id: u64,
    created: i64,
    accessed: i64,
    modified: i64,
    changed: i64,
    allocation: i64,
    length: i64,
    attributes: u32,
    reparse_tag: u32,
    links: u32,
    device_type: u32,
    characteristics: u32,
    reserved: u32,
    volume: u64,
    extended_id: [u8; 16],
}
const _: () = assert!(size_of::<Stat>() == 104);
const FILE_STAT_BASIC_BY_NAME_INFO: i32 = 3;
type Query = unsafe extern "system" fn(PCWSTR, i32, *mut Stat, u32) -> i32;

fn query() -> Option<Query> {
    static GET: OnceLock<Option<Query>> = OnceLock::new();
    *GET.get_or_init(|| {
        // SAFETY: KernelBase 随系统进程运行库常驻.只查找固定名称的系统导出,
        // 调用约定与 GetFileInformationByName 一致.缺失时不加载其他 DLL.
        unsafe {
            let module = GetModuleHandleW(windows::core::w!("kernelbase.dll")).ok()?;
            let procedure = GetProcAddress(module, windows::core::s!("GetFileInformationByName"))?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                Query,
            >(procedure))
        }
    })
}

pub(super) fn available() -> bool {
    query().is_some()
}

impl Stat {
    fn stamp(&self) -> Option<FileStamp> {
        // 仅接受本地普通文件和目录.目录在枚举前仍通过句柄复核.
        const ORDINARY: u32 = 0x02 | 0x04 | 0x20 | 0x80 | 0x2000;
        const DISK: u32 = 7;
        // 对应 WDK 的 FILE_REMOTE_DEVICE.盘符初筛后还要核对实际设备.
        const REMOTE: u32 = 0x10;
        let directory = self.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        if self.attributes & !(ORDINARY | FILE_ATTRIBUTE_DIRECTORY.0) != 0
            || (directory && self.length != 0)
            || self.reparse_tag != 0
            || self.links != 1
            || self.device_type != DISK
            || self.characteristics & REMOTE != 0
            || self.volume == 0
            || self.file_id == 0
            || u128::from_le_bytes(self.extended_id) != u128::from(self.file_id)
            || self.changed <= 0
        {
            return None;
        }
        // FILETIME 以 1601 年为起点, 单位为 100 ns.较早的时间交给标准库路径.
        let ticks = u64::try_from(self.modified)
            .ok()?
            .checked_sub(116_444_736_000_000_000)?;
        let modified = UNIX_EPOCH.checked_add(Duration::new(
            ticks / 10_000_000,
            (ticks % 10_000_000) as u32 * 100,
        ))?;
        Some(FileStamp {
            // 与 BY_HANDLE_FILE_INFORMATION 的 DWORD 卷号完全一致.
            id: FileId(u64::from(self.volume as u32), self.file_id),
            kind: if directory {
                ObjectKind::Directory
            } else {
                ObjectKind::File
            },
            bytes: self.length.try_into().ok()?,
            modified: Some(modified),
            changed: self.changed.into(),
            attributes: self.attributes,
        })
    }
}

pub(super) fn ordinary(path: &Path) -> Option<FileStamp> {
    let get = query()?;
    if !path.is_absolute() {
        return None;
    }
    let name = wide_path(path).ok()?;
    if matches!(name.get(name.len().checked_sub(2)?), Some(32 | 46)) {
        return None;
    }
    let mut stat = Stat::default();
    // SAFETY: UTF-16 路径以 NUL 结尾, 缓冲区大小与所选信息类严格匹配.
    // 系统同步返回, 不保留参数指针.
    let ok = unsafe {
        get(
            PCWSTR(name.as_ptr()),
            FILE_STAT_BASIC_BY_NAME_INFO,
            &raw mut stat,
            size_of::<Stat>() as u32,
        )
    };
    if ok == 0 { None } else { stat.stamp() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncertain_file_identity_or_location_requires_a_handle() {
        let local = || Stat {
            volume: 7,
            file_id: 42,
            extended_id: 42u128.to_le_bytes(),
            device_type: 7,
            attributes: 0x20,
            links: 1,
            changed: 100,
            modified: 116_444_736_000_000_001,
            ..Stat::default()
        };
        assert_eq!(local().stamp().unwrap().id, FileId(7, 42));
        for stat in [
            Stat {
                characteristics: 0x10,
                ..local()
            },
            Stat {
                device_type: 20,
                ..local()
            },
            Stat {
                attributes: 0x400,
                ..local()
            },
            Stat {
                reparse_tag: 1,
                ..local()
            },
            Stat {
                links: 2,
                ..local()
            },
            Stat {
                volume: 0,
                ..local()
            },
            Stat {
                extended_id: [0; 16],
                ..local()
            },
        ] {
            assert!(stat.stamp().is_none());
        }
    }
}
