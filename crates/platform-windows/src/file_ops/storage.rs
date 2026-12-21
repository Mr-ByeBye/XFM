use std::{
    ffi::OsString,
    fs::File,
    mem::size_of,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BusTypeNvme, BusTypeSata, GetDriveTypeW, GetVolumeNameForVolumeMountPointW,
            GetVolumePathNameW, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_GET_HOTPLUG_INFO,
                IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
                STORAGE_HOTPLUG_INFO, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
                StorageDeviceSeekPenaltyProperty, VOLUME_DISK_EXTENTS,
            },
            WindowsProgramming::DRIVE_FIXED,
        },
    },
    core::PCWSTR,
};
use xfm_platform::SearchStorage;

// 用实际挂载点定位卷, 避免把盘符下挂载的其他磁盘误当作同一设备
fn fixed_volume_name(path: &Path) -> Option<OsString> {
    let name = super::wide_path(path).ok()?;
    if !crate::preview::local_candidate(path) {
        return None;
    }
    let mut mount = vec![0u16; (name.len() + 2).max(261)];
    let mut volume = [0u16; 64];
    // 所有字符串均以 NUL 结尾, 调用同步完成, 输出缓冲区在调用期间有效
    unsafe {
        GetVolumePathNameW(PCWSTR(name.as_ptr()), &mut mount).ok()?;
        if GetDriveTypeW(PCWSTR(mount.as_ptr())) != DRIVE_FIXED {
            return None;
        }
        GetVolumeNameForVolumeMountPointW(PCWSTR(mount.as_ptr()), &mut volume).ok()?;
    }
    let end = volume.iter().position(|v| *v == 0)?;
    let device = OsString::from_wide(volume[..end].strip_suffix(&[b'\\' as u16])?);
    Some(device)
}

fn fixed_volume(path: &Path) -> Option<File> {
    // 只请求设备属性, 不申请卷的读写访问权限
    File::options()
        .access_mode(0)
        .open(fixed_volume_name(path)?)
        .ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SsdPair {
    SameDisk,
    SeparateDisks,
}

fn classify_pair(source: Option<u32>, target: Option<u32>) -> Option<SsdPair> {
    Some(if source? == target? {
        SsdPair::SameDisk
    } else {
        SsdPair::SeparateDisks
    })
}

// 不同卷可能共用物理盘.磁盘号只用于本次调度, 不作为文件身份或权限依据.
pub(super) fn internal_ssd_pair(source: &Path, target: &Path) -> Option<SsdPair> {
    let source = fixed_volume_name(source)?;
    let target = fixed_volume_name(target)?;
    let identify = |name: &OsString| {
        let volume = File::options().access_mode(0).open(name).ok()?;
        match device(&volume)? {
            Device::InternalSsd(id) => Some(id),
            Device::Other => None,
        }
    };
    let first = identify(&source)?;
    if source == target {
        return Some(SsdPair::SameDisk);
    }
    classify_pair(Some(first), identify(&target))
}

// 查询失败表示未知, 不影响正常的串行删除
pub(super) fn no_seek_penalty(path: &Path) -> Option<bool> {
    incurs_seek_penalty(&fixed_volume(path)?).map(|penalty| !penalty)
}

// USB 固态盘也可能被报告为固定盘.只允许能明确定位到一块不可热插拔内置盘的卷.
pub(super) fn internal_ssd(path: &Path) -> Option<bool> {
    Some(matches!(
        device(&fixed_volume(path)?)?,
        Device::InternalSsd(_)
    ))
}

enum Device {
    InternalSsd(u32),
    Other,
}

fn device(volume: &File) -> Option<Device> {
    if incurs_seek_penalty(volume)? {
        return Some(Device::Other);
    }
    let id = physical_disk(volume)?;
    // 只查询设备属性, 不打开磁盘的读写权限.
    let disk = File::options()
        .access_mode(0)
        .open(format!(r"\\.\PhysicalDrive{id}"))
        .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    #[repr(C)]
    struct Descriptor {
        data: STORAGE_DEVICE_DESCRIPTOR,
        tail: [u8; 1024],
    }
    let mut descriptor = Descriptor {
        data: Default::default(),
        tail: [0; 1024],
    };
    let mut hot = STORAGE_HOTPLUG_INFO::default();
    let mut first = 0;
    let mut second = 0;
    let handle = HANDLE(disk.as_raw_handle());
    // SAFETY: 非重叠句柄, 两个查询同步完成, 输入与输出缓冲区都在栈上, 容量与类型一致.
    unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some((&raw mut descriptor).cast()),
            size_of::<Descriptor>() as u32,
            Some(&mut first),
            None,
        )
        .ok()?;
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_GET_HOTPLUG_INFO,
            None,
            0,
            Some((&raw mut hot).cast()),
            size_of::<STORAGE_HOTPLUG_INFO>() as u32,
            Some(&mut second),
            None,
        )
        .ok()?;
    }
    Some(if internal(&descriptor.data, first, &hot, second) {
        Device::InternalSsd(id)
    } else {
        Device::Other
    })
}

fn internal(
    disk: &STORAGE_DEVICE_DESCRIPTOR,
    first: u32,
    hot: &STORAGE_HOTPLUG_INFO,
    second: u32,
) -> bool {
    disk.Size >= size_of::<STORAGE_DEVICE_DESCRIPTOR>() as u32
        && first >= disk.Size
        && hot.Size >= size_of::<STORAGE_HOTPLUG_INFO>() as u32
        && second >= hot.Size
        && (disk.BusType == BusTypeNvme || disk.BusType == BusTypeSata)
        && !disk.RemovableMedia
        && !hot.MediaRemovable
        && !hot.DeviceHotplug
        && !hot.MediaHotplug
}

pub(crate) fn search_storage(path: &Path) -> SearchStorage {
    let Some(file) = fixed_volume(path) else {
        return SearchStorage::default();
    };
    SearchStorage {
        rotational: incurs_seek_penalty(&file),
        physical_disk: physical_disk(&file),
    }
}

fn incurs_seek_penalty(file: &File) -> Option<bool> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut returned = 0;
    let size = size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32;
    // file 持有句柄直到同步查询返回, 输入输出均为栈上对应 Win32 结构
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some((&raw mut answer).cast()),
            size,
            Some(&mut returned),
            None,
        )
        .ok()?;
    }
    // 不把短响应中未填充的默认 false 当作固态介质
    reported_penalty(&answer, returned)
}

fn reported_penalty(answer: &DEVICE_SEEK_PENALTY_DESCRIPTOR, returned: u32) -> Option<bool> {
    let size = size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32;
    (returned >= size && answer.Size >= size).then_some(answer.IncursSeekPenalty)
}

fn physical_disk(file: &File) -> Option<u32> {
    // 一个区段足以确认普通分区的所属磁盘. 跨盘卷可能返回缓冲区不足, 保留未知
    let mut extents = VOLUME_DISK_EXTENTS::default();
    let mut returned = 0;
    // 卷句柄在同步调用结束前由 file 持有, 缓冲区为完整的单区段结构
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some((&raw mut extents).cast()),
            size_of::<VOLUME_DISK_EXTENTS>() as u32,
            Some(&mut returned),
            None,
        )
        .ok()?;
    }
    single_disk(&extents, returned)
}

fn single_disk(extents: &VOLUME_DISK_EXTENTS, returned: u32) -> Option<u32> {
    let disk = extents.Extents[0];
    (returned as usize >= size_of::<VOLUME_DISK_EXTENTS>()
        && extents.NumberOfDiskExtents == 1
        && disk.ExtentLength > 0
        && disk.DiskNumber != u32::MAX)
        .then_some(disk.DiskNumber)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_copy_rejects_unknown_external_and_incomplete_storage() {
        use windows::Win32::Storage::FileSystem::BusTypeUsb;
        let disk = STORAGE_DEVICE_DESCRIPTOR {
            Size: size_of::<STORAGE_DEVICE_DESCRIPTOR>() as u32,
            BusType: BusTypeNvme,
            ..Default::default()
        };
        let hot = STORAGE_HOTPLUG_INFO {
            Size: size_of::<STORAGE_HOTPLUG_INFO>() as u32,
            ..Default::default()
        };
        let check = |d: &STORAGE_DEVICE_DESCRIPTOR, h: &STORAGE_HOTPLUG_INFO| {
            internal(d, d.Size, h, h.Size)
        };
        assert!(check(&disk, &hot));
        assert!(!check(
            &STORAGE_DEVICE_DESCRIPTOR {
                BusType: BusTypeUsb,
                ..disk
            },
            &hot
        ));
        assert!(!check(
            &STORAGE_DEVICE_DESCRIPTOR {
                RemovableMedia: true,
                ..disk
            },
            &hot
        ));
        assert!(!check(&STORAGE_DEVICE_DESCRIPTOR::default(), &hot));
        assert!(!check(
            &disk,
            &STORAGE_HOTPLUG_INFO {
                DeviceHotplug: true,
                ..hot
            }
        ));
        assert!(!check(
            &disk,
            &STORAGE_HOTPLUG_INFO {
                MediaRemovable: true,
                ..hot
            }
        ));
        assert!(!check(
            &disk,
            &STORAGE_HOTPLUG_INFO {
                MediaHotplug: true,
                ..hot
            }
        ));
        assert!(!internal(&disk, disk.Size - 1, &hot, hot.Size));
        assert!(!internal(&disk, disk.Size, &hot, hot.Size - 1));
    }

    #[test]
    fn incomplete_seek_descriptor_does_not_imply_ssd() {
        let bytes = size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32;
        let mut data = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        assert_eq!(reported_penalty(&data, bytes), None);
        data.Size = bytes;
        assert_eq!(reported_penalty(&data, bytes - 1), None);
        assert_eq!(reported_penalty(&data, bytes), Some(false));
        data.IncursSeekPenalty = true;
        assert_eq!(reported_penalty(&data, bytes), Some(true));
    }

    #[test]
    fn disk_number_requires_a_complete_single_extent() {
        let mut data = VOLUME_DISK_EXTENTS::default();
        let bytes = size_of::<VOLUME_DISK_EXTENTS>() as u32;
        assert_eq!(single_disk(&data, bytes), None);
        data.NumberOfDiskExtents = 1;
        data.Extents[0].ExtentLength = 4096;
        assert_eq!(single_disk(&data, bytes), Some(0));
        data.Extents[0].DiskNumber = 7;
        assert_eq!(single_disk(&data, bytes), Some(7));
        // 同一磁盘上的不同分区偏移不应改变调度分组
        data.Extents[0].StartingOffset = 65536;
        assert_eq!(single_disk(&data, bytes), Some(7));
        assert_eq!(single_disk(&data, bytes - 1), None);
        data.NumberOfDiskExtents = 2;
        assert_eq!(single_disk(&data, bytes), None);
        data.NumberOfDiskExtents = 1;
        data.Extents[0].DiskNumber = u32::MAX;
        assert_eq!(single_disk(&data, bytes), None);
    }

    #[test]
    fn storage_rejects_nonlocal_and_relative_paths_before_lookup() {
        for path in [
            r"\\server\share\XFM.exe",
            r"C:config",
            "relative",
            "C:\\drive\0x",
        ] {
            assert_eq!(search_storage(Path::new(path)), SearchStorage::default());
        }
    }

    #[test]
    fn ordered_schedule_requires_two_known_internal_disks_or_a_shared_one() {
        assert_eq!(classify_pair(Some(0), Some(0)), Some(SsdPair::SameDisk));
        assert_eq!(
            classify_pair(Some(1), Some(0)),
            Some(SsdPair::SeparateDisks)
        );
        assert_eq!(classify_pair(None, Some(0)), None);
        assert_eq!(classify_pair(Some(0), None), None);
    }

    #[test]
    fn program_and_its_directory_share_storage_and_missing_paths_are_rechecked() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("测试程序.exe");
        // 盘符能入选不代表实际路径可用, 读取前必须另行核对
        assert!(!crate::preview::local(&exe));
        std::fs::write(&exe, []).unwrap();
        let storage = search_storage(dir.path());
        let program = search_storage(&exe);
        assert_eq!(internal_ssd(dir.path()), internal_ssd(&exe));
        assert_eq!(
            internal_ssd_pair(&exe, dir.path()) == Some(SsdPair::SameDisk),
            internal_ssd(dir.path()) == Some(true)
        );
        assert_eq!(internal_ssd_pair(&exe, Path::new("relative")), None);
        println!("XFM_STORAGE directory={storage:?} file={program:?}");
        assert_eq!(program, storage);
        assert_eq!(search_storage(&exe.canonicalize().unwrap()), storage);
        if storage.rotational.is_some() {
            assert!(crate::preview::local_candidate(&exe));
            assert_eq!(storage.rotational, no_seek_penalty(dir.path()).map(|v| !v));
        }
    }
}
