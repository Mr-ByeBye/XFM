//! 浏览使用只读会话, 仅向设备复制时申请写入权限
use super::*;
use std::{
    collections::HashSet,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};
use windows::{
    Win32::{Devices::PortableDevices::*, Foundation::GENERIC_READ},
    core::HSTRING,
};
use worker::Request;
use xfm_platform::PortableEntry;

mod transfer;
pub(crate) use transfer::transfer;
struct Device(IPortableDevice);
impl Drop for Device {
    fn drop(&mut self) {
        // 按字段顺序先释放内容和属性接口, 再在同一 STA 关闭已成功打开的会话
        unsafe {
            let _ = self.0.Close();
        }
    }
}

pub(crate) struct Session {
    content: IPortableDeviceContent,
    properties: IPortableDeviceProperties,
    keys: IPortableDeviceKeyCollection,
    device: String,
    arrival: Option<u64>,
    _handle: Device,
}

impl Session {
    fn open(device: String) -> io::Result<Self> {
        Self::connect(device, false)
    }
    fn connect(device: String, write: bool) -> io::Result<Self> {
        presence::check(&device)?;
        let arrival = presence::arrival(&device);
        // 当前线程已初始化 COM. 标识只来自实时 PnP 列表, Open 同步复制传入的客户端属性
        unsafe {
            let options: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
            options.SetStringValue(&WPD_CLIENT_NAME, w!("XFM"))?;
            options.SetUnsignedIntegerValue(
                &WPD_CLIENT_DESIRED_ACCESS,
                GENERIC_READ.0
                    | if write {
                        windows::Win32::Foundation::GENERIC_WRITE.0
                    } else {
                        0
                    },
            )?;
            let api: IPortableDevice =
                CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)?;
            api.Open(&HSTRING::from(&device), &options)?;
            let handle = Device(api);
            let content = handle.0.Content()?;
            let properties = content.Properties()?;
            Ok(Self {
                content,
                properties,
                keys: metadata::keys()?,
                device,
                arrival,
                _handle: handle,
            })
        }
    }

    fn values(&self, id: &str) -> io::Result<IPortableDeviceValues> {
        // id 由 WPD 枚举或持久 ID 映射返回. 同步读取必要属性, S_FALSE 的缺失值由解析层判断
        Ok(unsafe { self.properties.GetValues(&HSTRING::from(id), &self.keys)? })
    }

    fn resolve(&self, token: &str) -> io::Result<(String, PortableEntry)> {
        let (hint, persistent) =
            object::decode(&self.device, token).ok_or(io::ErrorKind::InvalidInput)?;
        let confirmed = |id: &str| {
            let values = self.values(id)?;
            if metadata::persistent(&values).as_deref() != Some(persistent) {
                return Err(io::ErrorKind::NotFound.into());
            }
            metadata::entry(&self.device, None, id, &values)?
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        };
        // 即使临时 ID 仍可用也必须核对持久 ID, 防止重新连接后同一个 ID 指向另一个对象
        if let Ok(entry) = confirmed(hint) {
            return Ok((hint.to_owned(), entry));
        }
        let id = object::translate(&self.content, persistent)?;
        let entry = confirmed(&id)?;
        Ok((id, entry))
    }

    fn folder(&self, request: &Request, token: &str) -> io::Result<String> {
        let steps = route::chain(&self.device, self.arrival, token)?;
        let anchor = steps.first().map_or(token, |step| step.parent);
        let mut id = if anchor.is_empty() {
            "DEVICE".to_owned()
        } else {
            let (id, entry) = self.resolve(anchor)?;
            if !entry.folder || !entry.available {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            id
        };
        // 从设备根或已验证的持久对象开始重新枚举. 每层必须在本次连接的唯一同名目录中
        // 完整重建旧令牌, 不能仅凭临时 ID 直接进入目录
        for step in steps {
            let items = self.list(request, &id, step.parent)?;
            if !items
                .iter()
                .any(|e| e.folder && e.available && e.id == step.token)
            {
                return Err(io::ErrorKind::NotFound.into());
            }
            id = step.raw.to_owned();
        }
        Ok(id)
    }

    fn list(&self, request: &Request, parent: &str, token: &str) -> io::Result<Vec<PortableEntry>> {
        request.check()?;
        // 不传筛选条件, 仅读取当前父对象的直接子项
        let items = unsafe {
            self.content
                .EnumObjects(0, &HSTRING::from(parent), None::<&IPortableDeviceValues>)?
        };
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        let mut remaining = 32 * 1024 * 1024usize;
        let mut last_check = Instant::now();
        loop {
            request.check()?;
            let mut ids = DeviceIds(vec![PWSTR::null(); 32]);
            let mut fetched = 0;
            // 输出字符串由 DeviceIds 回收, S_FALSE 也可能带有最后一批数据
            let result = unsafe { items.Next(&mut ids.0, &mut fetched) };
            result.ok()?;
            if fetched == 0 {
                break;
            }
            let batch = ids
                .0
                .get(..fetched as usize)
                .ok_or(io::ErrorKind::InvalidData)?;
            for ptr in batch {
                request.check()?;
                if last_check.elapsed() >= Duration::from_secs(1) {
                    presence::check(&self.device)?;
                    last_check = Instant::now();
                }
                if ptr.is_null() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                // Next 已返回 NUL 结尾字符串, 只在 DeviceIds 有效时读取
                let id = unsafe { ptr.to_string() }.map_err(|_| io::ErrorKind::InvalidData)?;
                if !object::valid(&id) || id == parent || id == "DEVICE" || !seen.insert(id.clone())
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                // 有故障的驱动可能无限返回对象. 触及上限整批报错, 不假装目录完整
                if seen.len() > 100_000 {
                    return Err(io::ErrorKind::OutOfMemory.into());
                }
                remaining = remaining
                    .checked_sub(id.len())
                    .ok_or(io::ErrorKind::OutOfMemory)?;
                let current = route::Parent {
                    raw: parent,
                    token,
                    arrival: self.arrival,
                };
                // 个别项目可能在枚举时被删除,禁止访问或缺少属性. 保留不可操作行,
                // 不让单项属性失败清空整个目录. 枚举失败和断连仍由外层报错
                let entry = self
                    .values(&id)
                    .and_then(|values| metadata::entry(&self.device, Some(current), &id, &values))
                    .unwrap_or_else(|_| Some(metadata::unavailable(&id)));
                if let Some(entry) = entry {
                    remaining = remaining
                        .checked_sub(entry.id.len() + entry.name.len())
                        .ok_or(io::ErrorKind::OutOfMemory)?;
                    entries.push(entry);
                }
            }
            if result == windows::Win32::Foundation::S_FALSE {
                break;
            }
        }
        route::disambiguate(&mut entries);
        Ok(entries)
    }
}

fn validate(device: &str, token: Option<&str>) -> io::Result<String> {
    let key = device_id(device).ok_or(io::ErrorKind::InvalidInput)?;
    if token.is_some_and(|t| t.starts_with('!')) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if token.is_some_and(|t| {
        object::decode(&key, t).is_none() && !(route::fallback(t) && t.len() <= 16384)
    }) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(key)
}

pub(crate) fn children(
    device: &str,
    parent: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> io::Result<Vec<PortableEntry>> {
    let device = validate(device, parent)?;
    let parent = parent.map(str::to_owned);
    worker::run(Some(cancel), Duration::from_secs(90), move |request| {
        let session = Session::open(device)?;
        request.check()?;
        let token = parent.as_deref().unwrap_or("");
        let id = session.folder(request, token)?;
        let items = session.list(request, &id, token)?;
        presence::check(&session.device)?;
        if (route::fallback(token) || items.iter().any(|e| route::fallback(&e.id)))
            && presence::arrival(&session.device) != session.arrival
        {
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(items)
    })
}

pub(crate) fn media_stream(
    device: &str,
    token: &str,
    name: &str,
    len: u64,
    modified: u64,
) -> io::Result<(Session, windows::Storage::Streams::IRandomAccessStream)> {
    use windows::Win32::System::{
        Com::{STGM_READ, STREAM_SEEK_SET},
        WinRT::{BSOS_DEFAULT, CreateRandomAccessStreamOverStream},
    };
    let session = Session::open(validate(device, Some(token))?)?;
    let (id, actual) = session.resolve(token)?;
    let stamp = actual
        .modified
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    if actual.name != name
        || !actual.available
        || actual.folder
        || actual.bytes != Some(len)
        || stamp != modified
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut input = None;
    let mut optimal = 0;
    // 仅媒体子进程的 MTA 使用该读取流, 播放器关闭后才释放设备会话.
    unsafe {
        session.content.Transfer()?.GetStream(
            &HSTRING::from(id),
            &WPD_RESOURCE_DEFAULT,
            STGM_READ.0,
            &mut optimal,
            &mut input,
        )?;
        let stream = input.ok_or(io::ErrorKind::InvalidData)?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let random: windows::Storage::Streams::IRandomAccessStream =
            CreateRandomAccessStreamOverStream(&stream, BSOS_DEFAULT)?;
        if random.Size()? != len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((session, random))
    }
}
fn verify(expected: &PortableEntry, actual: &PortableEntry) -> io::Result<()> {
    // resolve 已核实持久 ID. 临时 ID 可改变, 文件属性变化时要求刷新后重试
    if !actual.available
        || actual.folder
        || actual.name != expected.name
        || actual.bytes != expected.bytes
        || actual.modified != expected.modified
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verifies_object_properties_before_and_after_transfers() {
        let source = PortableEntry {
            id: object::encode("d", "1", "p1"),
            name: "照片.jpg".into(),
            available: true,
            folder: false,
            bytes: Some(125),
            modified: None,
            free: None,
            capacity: None,
        };
        assert!(verify(&source, &source).is_ok());
        for changed in [
            PortableEntry {
                folder: true,
                ..source.clone()
            },
            PortableEntry {
                bytes: None,
                ..source.clone()
            },
            PortableEntry {
                bytes: Some(130),
                ..source.clone()
            },
            PortableEntry {
                name: "其他.jpg".into(),
                ..source.clone()
            },
            PortableEntry {
                modified: Some(std::time::UNIX_EPOCH),
                ..source.clone()
            },
        ] {
            assert_eq!(
                verify(&source, &changed).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
