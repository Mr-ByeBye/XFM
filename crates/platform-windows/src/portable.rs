//! 无盘符便携设备. 设备 ID 仅供内存中的身份核对, 从不作为命令,路径或日志字段使用
mod browse;
mod incoming;
pub(super) use incoming::{capture, capture_device};
mod metadata;
mod object;
mod presence;
mod route;
mod stream;
mod worker;
pub(super) use browse::{children, media_stream, transfer};
use std::{collections::BTreeMap, io, thread, time::Duration};
use windows::{
    Win32::{
        Devices::PortableDevices::{
            GUID_DEVINTERFACE_WPD, IPortableDeviceManager, PortableDeviceManager,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
            },
            SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER, SFGAO_LINK},
        },
        UI::{
            Shell::{
                BHID_EnumItems, FOLDERID_ComputerFolder, IEnumShellItems, IShellItem,
                KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC,
                SHELLEXECUTEINFOW, SHGetIDListFromObject, SHGetKnownFolderItem, SIGDN,
                SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
                ShellExecuteExW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{GUID, PCWSTR, PWSTR, w},
};
use xfm_platform::PortableDevice;

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // 仅在本线程已成功初始化 STA 后创建, 析构时所有 Shell 接口均已释放
        unsafe {
            CoUninitialize();
        }
    }
}

// 调用方在 GPUI 后台执行器上等待. 线程池本身可能处于 MTA, Shell 接口不能直接跨线程传递
fn sta<T: Send + 'static>(run: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    worker::run(None, Duration::from_secs(6), move |_| run())
}

// 只接受 WPD 接口的设备根. U 盘等普通磁盘也可能注册在 WPD 总线上, 仍走原有盘符入口
fn device_id(value: &str) -> Option<String> {
    if value.len() > 4096 || value.chars().any(char::is_control) {
        return None;
    }
    let id = value.to_ascii_lowercase();
    let (instance, class) = id.strip_prefix(r"\\?\")?.rsplit_once("#{")?;
    if GUID::try_from(class.strip_suffix('}')?).ok()? != GUID_DEVINTERFACE_WPD
        || !instance.contains('#')
        || instance.contains(['\\', '/', ':', '"'])
        || [
            "usbstor#",
            "scsi#disk",
            "storage#volume",
            "storage#removablemedia",
            "harddiskvolume",
            "volume{",
        ]
        .iter()
        .any(|s| instance.contains(s))
    {
        return None;
    }
    Some(id)
}

fn shell_id(value: &str) -> Option<String> {
    // 系统版本和 SIGDN 选项不同, 设备名可能为裸 PnP ID, 也可能包含"此电脑"父项
    const COMPUTER: &str = r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\";
    let raw = if value
        .get(..COMPUTER.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(COMPUTER))
    {
        &value[COMPUTER.len()..]
    } else {
        value
    };
    device_id(raw.strip_suffix('\\').unwrap_or(raw))
}

fn label(value: &str) -> Option<String> {
    let clean = value.trim();
    if clean.is_empty() || clean.starts_with(r"\\") || clean.starts_with("::{") {
        return None;
    }
    let name = clean
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    (!name.is_empty()).then_some(name)
}

struct DeviceIds(Vec<PWSTR>);
impl Drop for DeviceIds {
    fn drop(&mut self) {
        for value in &self.0 {
            // GetDevices 和 Next 的输出字符串由 COM 分配. 缓冲区预先清零, 失败时也释放已填槽位
            if !value.is_null() {
                unsafe {
                    CoTaskMemFree(Some(value.0.cast()));
                }
            }
        }
    }
}

fn friendly(manager: &IPortableDeviceManager, id: PCWSTR) -> Option<String> {
    let mut name = [0u16; 1024];
    for description in [false, true] {
        let mut len = name.len() as u32;
        let out = PWSTR(name.as_mut_ptr());
        // ID 由当前 DeviceIds 持有, 两个同步 API 只在调用期写入指定容量的缓冲区
        let result = unsafe {
            if description {
                manager.GetDeviceDescription(id, out, &mut len)
            } else {
                manager.GetDeviceFriendlyName(id, out, &mut len)
            }
        };
        if result.is_ok()
            && let Some(end) = name.iter().position(|&c| c == 0)
            && let Some(title) = label(&String::from_utf16_lossy(&name[..end]))
        {
            return Some(title);
        }
        name.fill(0);
    }
    None
}

fn connected() -> io::Result<BTreeMap<String, Option<String>>> {
    let live = presence::interfaces()?;
    if live.is_empty() {
        return Ok(BTreeMap::new());
    }
    // 每次创建新管理器取得最新快照, 不连接设备,不读取内部存储
    let manager: IPortableDeviceManager =
        unsafe { CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)? };
    let mut count = 0;
    // 第一次传 NULL 查询所需指针槽数量
    unsafe {
        manager.RefreshDeviceList()?;
        manager.GetDevices(std::ptr::null_mut(), &mut count)?;
    }
    if count == 0 {
        return Ok(BTreeMap::new());
    }
    if count > 256 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut ids = DeviceIds(vec![PWSTR::null(); count as usize]);
    // count 对应实际槽数. 第二次调用只允许写入这些槽, 包括插拔期间的部分返回
    unsafe {
        manager.GetDevices(ids.0.as_mut_ptr(), &mut count)?;
    }
    let mut devices = BTreeMap::new();
    for id in ids.0.iter().take(count as usize).filter(|s| !s.is_null()) {
        // WPD 返回零结尾字符串. 拒绝有损转换后可能发生碰撞的设备标识
        let Ok(raw) = (unsafe { id.to_string() }) else {
            continue;
        };
        if let Some(key) = device_id(&raw).filter(|id| live.contains(id)) {
            devices
                .entry(key)
                .or_insert_with(|| friendly(&manager, PCWSTR(id.0)));
        }
    }
    Ok(devices)
}

fn display(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // Shell 分配的字符串在复制后立即释放, 包括 UTF-16 解码失败路径
    unsafe {
        let value = item.GetDisplayName(kind).ok()?;
        if value.is_null() {
            return None;
        }
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        text
    }
}

fn shell_items(
    devices: &BTreeMap<String, Option<String>>,
) -> io::Result<BTreeMap<String, Option<IShellItem>>> {
    let mut matches = BTreeMap::new();
    if devices.is_empty() {
        return Ok(matches);
    }
    // 只枚举"此电脑"直属项. 不按路径解析, 不扫描设备内部或挂载目录
    let computer: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None)? };
    let items: IEnumShellItems =
        unsafe { computer.BindToHandler(None::<&IBindCtx>, &BHID_EnumItems)? };
    loop {
        let mut slot = [None];
        let mut count = 0;
        // 传一个空槽供枚举器写入, 接口在当前 STA 内使用和释放
        unsafe {
            items.Next(&mut slot, Some(&mut count))?;
        }
        let [Some(item)] = slot else {
            break;
        };
        if count == 0 {
            break;
        }
        // 有些驱动仅在相对解析名中提供 WPD ID. 常规磁盘和共享无须再查第二次
        let absolute = display(&item, SIGDN_DESKTOPABSOLUTEPARSING);
        let Some(id) = absolute
            .as_deref()
            .and_then(shell_id)
            .or_else(|| {
                if absolute.as_deref().is_some_and(|name| {
                    name.as_bytes().get(1) == Some(&b':')
                        || name.starts_with(r"\\") && !name.starts_with(r"\\?\")
                }) {
                    return None;
                }
                display(&item, SIGDN_PARENTRELATIVEPARSING)
                    .as_deref()
                    .and_then(shell_id)
            })
            .filter(|id| devices.contains_key(id))
        else {
            continue;
        };
        // 只查询命中的 WPD 项的属性, 不主动探测其他磁盘或网络卷
        let mask = SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_LINK;
        if let Ok(flags) = unsafe { item.GetAttributes(mask) } {
            // 相同 ID 有歧义,是盘符或快捷方式时, 显式拒绝而不走未注册设备的后备入口
            matches
                .entry(id)
                .and_modify(|entry| *entry = None)
                .or_insert((flags & mask == SFGAO_FOLDER).then_some(item));
        }
    }
    Ok(matches)
}

fn project(
    connected: BTreeMap<String, Option<String>>,
    shell: io::Result<BTreeMap<String, Option<IShellItem>>>,
) -> io::Result<Vec<PortableDevice>> {
    let mut devices = Vec::new();
    for (id, name) in connected {
        let item = match shell.as_ref().ok().and_then(|items| items.get(&id)) {
            Some(Some(item)) => Some(item),
            // USB 手机或平板的驱动就绪可能比 Shell 注册更早, 此时保留已识别的入口.
            // 不接受未匹配的通用总线项, 它们也可能是系统为盘符创建的别名
            None if id.contains("usb#vid_") => None,
            _ => continue,
        };
        let name = item
            .and_then(|i| display(i, SIGDN_NORMALDISPLAY))
            .and_then(|s| label(&s))
            .or(name)
            .unwrap_or_else(|| xfm_core::tr("便携设备").to_owned());
        devices.push(PortableDevice { id, name });
    }
    if devices.is_empty() {
        shell?;
    }
    Ok(devices)
}

// 普通无设备轮询只读 PnP 接口, 不在主进程内初始化 WPD 或遍历此电脑
pub(super) fn has_interfaces() -> io::Result<bool> {
    Ok(!presence::interfaces()?.is_empty())
}

pub(super) fn devices() -> io::Result<Vec<PortableDevice>> {
    sta(|| {
        let connected = connected()?;
        // 对已取得友好名称的 USB 设备无需枚举其他 Shell 项 (可能有离线网络位置)
        let shell = if connected
            .iter()
            .all(|(id, name)| id.contains("usb#vid_") && name.is_some())
        {
            Ok(BTreeMap::new())
        } else {
            shell_items(&connected)
        };
        let mut devices = project(connected, shell)?;
        if !devices.is_empty() {
            let now = presence::interfaces()?;
            devices.retain(|d| now.contains(&d.id));
        }
        Ok(devices)
    })
}

pub(super) fn open(id: &str) -> io::Result<()> {
    let id = device_id(id).ok_or(io::ErrorKind::InvalidInput)?;
    worker::run(
        Some(Default::default()),
        Duration::from_secs(8),
        move |request| {
            let mut present = connected()?;
            present.retain(|key, _| key == &id);
            if present.is_empty() {
                return Err(io::ErrorKind::NotFound.into());
            }
            let item = shell_items(&present)?
                .remove(&id)
                .flatten()
                .ok_or(io::ErrorKind::NotConnected)?;
            presence::check(&id)?;
            request.check()?;
            // 点击时重新枚举且精确匹配. 仅将系统给出的绝对 PIDL 传给固定的 open 动作,
            // 没有用户路径,命令行,显示名匹配或打开其他位置的后备动作
            unsafe {
                let pidl = SHGetIDListFromObject(&item)?;
                if pidl.is_null() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut info = SHELLEXECUTEINFOW {
                    cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                    lpIDList: pidl.cast(),
                    lpVerb: w!("open"),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                let result = request
                    .check()
                    .and_then(|_| ShellExecuteExW(&mut info).map_err(io::Error::from));
                CoTaskMemFree(Some(pidl.cast()));
                result
            }
        },
    )
}

#[cfg(test)]
mod tests;
