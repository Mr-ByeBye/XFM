use super::*;
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, PROPERTYKEY},
        System::Com::IDataObject,
        UI::Shell::{
            ILGetSize, IShellItem2, IShellItemArray, SHCreateItemFromIDList,
            SHCreateShellItemArrayFromDataObject, SIGDN_PARENTRELATIVEEDITING,
            SIGDN_PARENTRELATIVEFORADDRESSBAR,
        },
    },
    core::{Interface, Result},
};
use xfm_platform::{ShellName, ShellRequest, ShellSelection};

// 在源释放 IDataObject 前只复制 Shell 项标识. 后台 STA 重建 COM 对象并解析名称, 不在窗口中读取设备内容.
fn capture_ids(data: &IDataObject) -> Result<Vec<Vec<u8>>> {
    let mut ids = Vec::new();
    let mut bytes = 0;
    unsafe {
        let array: IShellItemArray = SHCreateShellItemArrayFromDataObject(data)?;
        let count = array.GetCount()?;
        if !(1..=100000).contains(&count) {
            return Err(E_INVALIDARG.into());
        }
        for i in 0..count {
            let id = SHGetIDListFromObject(&array.GetItemAt(i)?)?;
            let len = ILGetSize(Some(id)) as usize;
            bytes += len;
            if len < 2 || bytes > 64 * 1024 * 1024 {
                CoTaskMemFree(Some(id.cast()));
                return Err(E_INVALIDARG.into());
            }
            ids.push(std::slice::from_raw_parts(id.cast::<u8>(), len).to_vec());
            CoTaskMemFree(Some(id.cast()));
        }
    }
    Ok(ids)
}

// 同时提供虚拟文件的 Shell 来源需要先验证设备身份. 仅在接收工作线程的 STA 上调用.
pub(crate) fn capture_device(data: &IDataObject) -> Option<ShellRequest> {
    let selection = resolve(capture_ids(data).ok()?).ok()?;
    Some(Box::new(move || Ok(selection)))
}

pub(crate) fn capture(data: &IDataObject) -> Result<ShellRequest> {
    let ids = capture_ids(data)?;
    Ok(Box::new(move || {
        worker::run(
            Some(Default::default()),
            Duration::from_secs(60),
            move |_| resolve(ids),
        )
    }))
}
fn name(item: &IShellItem) -> io::Result<ShellName> {
    let mut names = vec![];
    let mut bytes = None;
    // System.FileName 与 System.Size. 取真实扩展名, 不用 UI 隐藏扩展名后的文本猜测.
    const NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x41cf5ae0_f75a_4806_bd87_59c7d9248eb9),
        pid: 100,
    };
    const SIZE: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
        pid: 12,
    };
    let flags = unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_LINK | SFGAO_FILESYSTEM)? };
    if flags & (SFGAO_LINK | SFGAO_FILESYSTEM) != Default::default() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let folder = flags & SFGAO_FOLDER == SFGAO_FOLDER;
    if let Ok(detail) = item.cast::<IShellItem2>() {
        // GetString 成功返回由调用方释放的任务内存.
        unsafe {
            use windows::Win32::Devices::PortableDevices::{
                WPD_OBJECT_NAME, WPD_OBJECT_ORIGINAL_FILE_NAME,
            };
            for key in [&WPD_OBJECT_ORIGINAL_FILE_NAME, &NAME, &WPD_OBJECT_NAME] {
                if let Ok(ptr) = detail.GetString(key)
                    && !ptr.is_null()
                {
                    if let Ok(value) = ptr.to_string()
                        && !value.is_empty()
                        && !names.contains(&value)
                    {
                        names.push(value)
                    }
                    CoTaskMemFree(Some(ptr.0.cast()));
                }
                if !folder && !names.is_empty() {
                    break;
                }
            }
            if !folder {
                bytes = detail.GetUInt64(&SIZE).ok()
            }
        }
    }
    if names.is_empty() || folder {
        for kind in [
            SIGDN_PARENTRELATIVEEDITING,
            SIGDN_PARENTRELATIVEFORADDRESSBAR,
            SIGDN_NORMALDISPLAY,
        ] {
            if let Some(value) = display(item, kind)
                && !names.contains(&value)
            {
                names.push(value)
            }
        }
    }
    Ok(ShellName {
        names,
        folder,
        bytes,
    })
}
fn resolve(ids: Vec<Vec<u8>>) -> io::Result<ShellSelection> {
    let mut items = Vec::new();
    let mut parent = None;
    let mut key = None;
    for id in ids {
        // PIDL 由 Shell 在 capture 产生且完整保留, Shell 在本次调用期间借用.
        let item: IShellItem = unsafe { SHCreateItemFromIDList(id.as_ptr().cast())? };
        let folder = unsafe { item.GetParent()? };
        let absolute =
            display(&folder, SIGDN_DESKTOPABSOLUTEPARSING).ok_or(io::ErrorKind::InvalidData)?;
        if key.get_or_insert_with(|| absolute.clone()) != &absolute {
            return Err(io::ErrorKind::Unsupported.into());
        }
        parent = Some(folder);
        items.push(name(&item)?);
    }
    let mut current = parent.ok_or(io::ErrorKind::InvalidData)?;
    let mut parents = vec![];
    for _ in 0..=96 {
        if let Some(device) = [SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_PARENTRELATIVEPARSING]
            .into_iter()
            .find_map(|k| shell_id(&display(&current, k)?))
        {
            parents.reverse();
            return Ok(ShellSelection {
                device,
                parents,
                items,
            });
        }
        parents.push(name(&current)?);
        current = unsafe { current.GetParent()? };
    }
    Err(io::ErrorKind::Unsupported.into())
}
