//! 只接受已挂载盘符对应的 USB 存储设备, 不强制卸载, 不弹出上级 Hub
use std::{
    fs::File,
    io,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::HANDLE,
        Storage::FileSystem::BusTypeUsb,
        System::{IO::DeviceIoControl, Ioctl::*},
    },
    core::PCWSTR,
};

fn number(file: &File) -> Option<u32> {
    let mut id = STORAGE_DEVICE_NUMBER::default();
    let mut n = 0;
    // 零访问权限的设备句柄, 同步查询期间缓冲区保持有效
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&raw mut id).cast()),
            size_of_val(&id) as u32,
            Some(&mut n),
            None,
        )
        .ok()?;
    }
    (n as usize >= size_of_val(&id)).then_some(id.DeviceNumber)
}
fn usb_drive(root: &Path) -> Option<u32> {
    let path = root.to_str()?.as_bytes();
    if path.len() != 3 || !path[0].is_ascii_alphabetic() || &path[1..] != b":\\" {
        return None;
    }
    let file = File::options()
        .access_mode(0)
        .open(format!(r"\\.\{}:", path[0] as char))
        .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut data = [0u64; 512];
    let mut n = 0;
    // 设备描述符中的总线类型只在返回完整固定头后读取
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of_val(&query) as u32,
            Some(data.as_mut_ptr().cast()),
            size_of_val(&data) as u32,
            Some(&mut n),
            None,
        )
        .ok()?;
        if (n as usize) < size_of::<STORAGE_DEVICE_DESCRIPTOR>()
            || (*data.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>()).BusType != BusTypeUsb
        {
            return None;
        }
    }
    number(&file)
}
fn removable(node: u32) -> bool {
    let mut value = 0u32;
    let mut size = 4;
    let mut kind = Default::default();
    // 仅查询一个 DWORD, 不沿可移除设备继续向上查找
    unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_Capabilities,
            &mut kind,
            Some((&raw mut value).cast()),
            &mut size,
            0,
        ) == CR_SUCCESS
            && kind == DEVPROP_TYPE_UINT32
            && size == 4
            && value & CM_DEVCAP_REMOVABLE.0 != 0
    }
}
pub(super) fn identify(root: &Path) -> Option<(String, u32)> {
    let disk = usb_drive(root)?;
    let mut n = 0;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    // 枚举已连接的磁盘接口, 用系统属性转换为设备实例, 不猜测实例路径
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(
            &mut n,
            &GUID_DEVINTERFACE_DISK,
            PCWSTR::null(),
            flags,
        ) != CR_SUCCESS
            || !(2..=1048576).contains(&n)
        {
            return None;
        }
        let mut list = vec![0u16; n as usize];
        if CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_DISK, PCWSTR::null(), &mut list, flags)
            != CR_SUCCESS
        {
            return None;
        }
        for raw in list.split(|v| *v == 0).take_while(|v| !v.is_empty()) {
            let path = std::ffi::OsString::from_wide(raw);
            let Ok(file) = File::options().access_mode(0).open(path) else {
                continue;
            };
            if number(&file) != Some(disk) {
                continue;
            }
            let mut instance = [0u16; 512];
            let mut size = size_of_val(&instance) as u32;
            let mut kind = Default::default();
            // split 返回的接口名后面必须在原切片中有 NUL
            let name = windows::core::HSTRING::from_wide(raw);
            if CM_Get_Device_Interface_PropertyW(
                &name,
                &DEVPKEY_Device_InstanceId,
                &mut kind,
                Some(instance.as_mut_ptr().cast()),
                &mut size,
                0,
            ) != CR_SUCCESS
                || kind != DEVPROP_TYPE_STRING
                || size < 4
                || instance.get(size as usize / 2 - 1) != Some(&0)
            {
                return None;
            }
            let mut node = 0;
            if CM_Locate_DevNodeW(
                &mut node,
                PCWSTR(instance.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            ) != CR_SUCCESS
            {
                return None;
            }
            for _ in 0..6 {
                let mut buf = [0u16; 512];
                if CM_Get_Device_IDW(node, &mut buf, 0) != CR_SUCCESS {
                    return None;
                }
                let id = String::from_utf16(&buf[..buf.iter().position(|n| *n == 0)?]).ok()?;
                if id.starts_with("USB\\VID_")
                    || id.starts_with("USBSTOR\\")
                    || id.starts_with("SCSI\\DISK")
                {
                    if removable(node) {
                        return Some((format!("{disk}/{id}"), node));
                    }
                    if id.starts_with("USB\\VID_") {
                        return None;
                    }
                } else {
                    return None;
                }
                let mut parent = 0;
                if CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS {
                    return None;
                }
                node = parent;
            }
        }
    }
    None
}
pub(super) fn request(root: &Path, token: &str) -> io::Result<()> {
    let (_, node) = identify(root)
        .filter(|(id, _)| id == token)
        .ok_or(io::ErrorKind::NotConnected)?;
    let mut veto = Default::default();
    let mut name = [0u16; 512];
    // 已释放所有查询句柄, 由系统检查占用和否决, 不进行第二次强制尝试
    if unsafe { CM_Request_Device_EjectW(node, Some(&mut veto), Some(&mut name), 0) } == CR_SUCCESS
    {
        Ok(())
    } else {
        Err(io::ErrorKind::ResourceBusy.into())
    }
}
