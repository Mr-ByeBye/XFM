//! WPD 管理器和资源管理器都可能保留拔出设备的缓存. 每次与当前已启用的 PnP 接口取交集.
use super::*;
use std::collections::BTreeSet;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_BUFFER_SMALL, CR_SUCCESS,
};

pub(super) fn interfaces() -> io::Result<BTreeSet<String>> {
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    for _ in 0..3 {
        let mut size = 0;
        // 只查询当前已连接的 WPD 设备接口. 不读取设备内容, 不包含未连接的历史记录
        let rc = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut size,
                &GUID_DEVINTERFACE_WPD,
                PCWSTR::null(),
                flags,
            )
        };
        if rc != CR_SUCCESS || size > 1024 * 1024 {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if size <= 1 {
            return Ok(BTreeSet::new());
        }
        let mut buffer = vec![0u16; size as usize];
        // Windows 按传入切片长度写入 MULTI_SZ, 两次调用之间新增接口时重新查询大小
        let rc = unsafe {
            CM_Get_Device_Interface_ListW(
                &GUID_DEVINTERFACE_WPD,
                PCWSTR::null(),
                &mut buffer,
                flags,
            )
        };
        if rc == CR_SUCCESS {
            return Ok(parse(&buffer));
        }
        if rc != CR_BUFFER_SMALL {
            return Err(io::ErrorKind::NotConnected.into());
        }
    }
    Err(io::ErrorKind::WouldBlock.into())
}

fn parse(buffer: &[u16]) -> BTreeSet<String> {
    buffer
        .split(|n| *n == 0)
        .take_while(|s| !s.is_empty())
        .filter_map(|part| String::from_utf16(part).ok().and_then(|s| device_id(&s)))
        .collect()
}

pub(super) fn check(id: &str) -> io::Result<()> {
    if interfaces()?.contains(id) {
        Ok(())
    } else {
        Err(io::ErrorKind::NotConnected.into())
    }
}

/// 同一 USB 接口重插后可能复用完全相同的 ID. 仅缺少持久 ID 的目录要求核对到达时间
pub(super) fn arrival(id: &str) -> Option<u64> {
    use windows::{
        Win32::Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_PropertyW,
                CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW,
            },
            Properties::{
                DEVPKEY_Device_InstanceId, DEVPKEY_Device_LastArrivalDate, DEVPROP_TYPE_FILETIME,
                DEVPROP_TYPE_STRING, DEVPROPTYPE,
            },
        },
        core::HSTRING,
    };
    let mut instance = [0u16; 512];
    let mut kind = DEVPROPTYPE::default();
    let mut size = size_of_val(&instance) as u32;
    let mut node = 0;
    let mut stamp = 0u64;
    // 三个配置管理器调用均为同步. 缓冲区长度按字节传递, 在用作字符串前核对类型和终止符
    unsafe {
        if CM_Get_Device_Interface_PropertyW(
            &HSTRING::from(id),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(instance.as_mut_ptr().cast()),
            &mut size,
            0,
        ) != CR_SUCCESS
            || kind != DEVPROP_TYPE_STRING
            || size < 4
            || !size.is_multiple_of(2)
            || instance.get(size as usize / 2 - 1) != Some(&0)
        {
            return None;
        }
        if CM_Locate_DevNodeW(
            &mut node,
            PCWSTR(instance.as_ptr()),
            CM_LOCATE_DEVNODE_NORMAL,
        ) != CR_SUCCESS
        {
            return None;
        }
        size = size_of_val(&stamp) as u32;
        if CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_LastArrivalDate,
            &mut kind,
            Some(std::ptr::from_mut(&mut stamp).cast()),
            &mut size,
            0,
        ) != CR_SUCCESS
            || kind != DEVPROP_TYPE_FILETIME
            || size != 8
            || stamp == 0
        {
            return None;
        }
    }
    Some(stamp)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plug_snapshot_uses_exact_identity_and_stops_at_double_nul() {
        let phone = r"\\?\usb#vid_17ef&pid_1abc#A#{6ac27878-a6fa-4155-ba85-f98f491d4f33}";
        let stale = phone.replace("#A#", "#B#");
        let buffer: Vec<_> = format!("{phone}\0{phone}\0C:\\\0\0{stale}\0\0")
            .encode_utf16()
            .collect();
        let live = parse(&buffer);
        assert_eq!(live, BTreeSet::from([phone.to_ascii_lowercase()]));
        assert!(parse(&[0u16, 0]).is_empty());
        assert!(!live.contains(&stale.to_ascii_lowercase()));
    }
}
