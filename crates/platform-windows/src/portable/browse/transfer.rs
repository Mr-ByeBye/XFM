use super::*;
mod mutation;
use mutation::Names;
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use windows::{
    Win32::System::Com::{STGC_DEFAULT, STGM_READ},
    core::Interface,
};
use xfm_platform::PortableIo;

// 只在预约和释放时持锁. 前台传输可请求取消预览, 不能抢占另一项传输.
static BUSY: std::sync::Mutex<Option<(bool, Arc<AtomicBool>)>> = std::sync::Mutex::new(None);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        *BUSY.lock().unwrap_or_else(|p| p.into_inner()) = None
    }
}

pub(crate) fn transfer(
    device: &str,
    write: bool,
    cancel: Arc<AtomicBool>,
    run: &mut (dyn FnMut(&dyn PortableIo) + Send),
    preview: bool,
) -> io::Result<()> {
    let device = validate(device, None)?;
    // 同一进程串行提交, 避免两个窗口同时检查同名对象后写入.
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        {
            let mut guard = BUSY.lock().map_err(|_| io::ErrorKind::Other)?;
            match guard.as_ref() {
                None => {
                    *guard = Some((preview, cancel.clone()));
                    break;
                }
                Some((true, token)) if !preview => token.store(true, Ordering::Release),
                Some((false, _)) if !preview => return Err(io::ErrorKind::WouldBlock.into()),
                _ => {}
            }
        }
        if started.elapsed() > Duration::from_secs(5) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        thread::sleep(Duration::from_millis(25));
    }
    let _permit = Permit;
    thread::scope(|scope| {
        thread::Builder::new()
            .name("xfm-wpd-transfer".into())
            .spawn_scoped(scope, move || {
                // COM 对象只在此 STA 使用, 回调结束后先关闭会话再释放 apartment.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
                }
                let _sta = Apartment;
                let request = Request::transfer(cancel);
                request.check()?;
                let session = Session::connect(device, write)?;
                run(&Transfer {
                    names: Default::default(),
                    session,
                    request,
                    write,
                });
                Ok(())
            })?
            .join()
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?
    })
}

struct Transfer {
    names: RefCell<Option<Names>>,
    session: Session,
    request: Request,
    write: bool,
}
impl Transfer {
    fn check(&self) -> io::Result<()> {
        self.request.check()?;
        presence::check(&self.session.device)?;
        if presence::arrival(&self.session.device) != self.session.arrival {
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(())
    }
    fn properties(
        &self,
        parent: &str,
        name: &str,
        size: Option<u64>,
    ) -> io::Result<(String, IPortableDeviceValues)> {
        if !self.write
            || parent.is_empty()
            || name.is_empty()
            || name.contains(['/', '\\', ':', '\0'])
            || matches!(name, "." | "..")
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.check()?;
        let raw = self.session.folder(&self.request, parent)?;
        self.reserve(&raw, parent, name)?;
        self.request.check()?;
        // Set...Value 同步复制参数, 属性容器与 HSTRING 均在当前 STA 内有效.
        unsafe {
            let values: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
            values.SetStringValue(&WPD_OBJECT_PARENT_ID, &HSTRING::from(&raw))?;
            values.SetStringValue(&WPD_OBJECT_NAME, &HSTRING::from(name))?;
            values.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, &HSTRING::from(name))?;
            if let Some(n) = size {
                values.SetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE, n)?;
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_GENERIC_FILE)?;
                values.SetGuidValue(&WPD_OBJECT_FORMAT, &WPD_OBJECT_FORMAT_UNSPECIFIED)?;
            } else {
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_FOLDER)?;
                values.SetGuidValue(&WPD_OBJECT_FORMAT, &WPD_OBJECT_FORMAT_PROPERTIES_ONLY)?;
            }
            Ok((raw, values))
        }
    }
    fn created(
        &self,
        ids: DeviceIds,
        raw: &str,
        parent: &str,
        name: &str,
        size: Option<u64>,
    ) -> io::Result<String> {
        let ptr = ids.0[0];
        if ptr.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // WPD 返回 CoTaskMem 字符串, 由 DeviceIds 持有直到完成转换.
        let id = unsafe { ptr.to_string() }.map_err(|_| io::ErrorKind::InvalidData)?;
        let values = self.session.values(&id)?;
        let context = route::Parent {
            raw,
            token: parent,
            arrival: self.session.arrival,
        };
        let entry = metadata::entry(&self.session.device, Some(context), &id, &values)?
            .ok_or(io::ErrorKind::InvalidData)?;
        if entry.name != name
            || entry.folder != size.is_none()
            || entry.bytes != size
            || (entry.folder && !entry.available)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        presence::check(&self.session.device)?;
        Ok(entry.id)
    }
}

impl PortableIo for Transfer {
    fn confirm(&self, parent: &str, item: &PortableEntry) -> io::Result<()> {
        self.identify(parent, item).map(drop)
    }
    fn remove_one(&self, parent: &str, item: &PortableEntry) -> io::Result<()> {
        self.erase(parent, item)
    }
    fn rename(&self, parent: &str, item: &PortableEntry, name: &str) -> io::Result<()> {
        self.rename_object(parent, item, name)
    }
    fn relocate(&self, parent: &str, item: &PortableEntry, dest: &str) -> io::Result<bool> {
        self.move_object(parent, item, dest)
    }
    fn validate_target(&self, item: &PortableEntry, parent: &str) -> io::Result<()> {
        self.placement(item, parent)
    }
    fn children(&self, parent: &str) -> io::Result<Vec<PortableEntry>> {
        self.check()?;
        let raw = self.session.folder(&self.request, parent)?;
        let items = self.session.list(&self.request, &raw, parent)?;
        if self.write {
            self.names.replace(Some(Names::new(&raw, &items)));
        }
        Ok(items)
    }
    fn preview_thumbnail(&self, entry: &PortableEntry, sink: &mut dyn io::Write) -> io::Result<()> {
        self.check()?;
        let (id, actual) = self.session.resolve(&entry.id)?;
        verify(entry, &actual)?;
        let mut optimal = 0;
        let mut input = None;
        // WPD 缩略图是独立资源, 不以原图长度分配, 保持在同一 STA 内.
        unsafe {
            self.session.content.Transfer()?.GetStream(
                &HSTRING::from(&id),
                &WPD_RESOURCE_THUMBNAIL,
                STGM_READ.0,
                &mut optimal,
                &mut input,
            )?;
        }
        let input = input.ok_or(io::ErrorKind::InvalidData)?;
        let mut buf = vec![0u8; 65536];
        let mut total = 0;
        loop {
            self.request.check()?;
            let mut n = 0;
            // Read 同步写入当前缓冲区, 输出字节数经检查才交给调用方.
            unsafe {
                input
                    .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n))
                    .ok()?;
            }
            if n == 0 {
                break;
            }
            total += n;
            if n as usize > buf.len() || total > 8 * 1024 * 1024 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            sink.write_all(&buf[..n as usize])?;
        }
        if total == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.check()
    }
    fn download(&self, entry: &PortableEntry, sink: &mut (dyn io::Write + Send)) -> io::Result<()> {
        self.check()?;
        let (id, current) = self.session.resolve(&entry.id)?;
        verify(entry, &current)?;
        let remaining = entry.bytes.ok_or(io::ErrorKind::InvalidData)?;
        let mut optimal = 0;
        let mut input = None;
        // 接口与输出参数属于当前线程. 每次同步读取最多写满分配的缓冲区.
        unsafe {
            self.session.content.Transfer()?.GetStream(
                &HSTRING::from(&id),
                &WPD_RESOURCE_DEFAULT,
                STGM_READ.0,
                &mut optimal,
                &mut input,
            )?;
        }
        let input = input.ok_or(io::ErrorKind::InvalidData)?;
        stream::receive(&self.request, &input, remaining, optimal, sink)?;
        drop(input);
        let (after, actual) = self.session.resolve(&entry.id)?;
        if after != id {
            return Err(io::ErrorKind::NotFound.into());
        }
        verify(entry, &actual)?;
        self.check()
    }
    fn create_folder(&self, parent: &str, name: &str) -> io::Result<String> {
        let (raw, values) = self.properties(parent, name, None)?;
        let mut ids = DeviceIds(vec![PWSTR::null()]);
        // 输出槽及属性容器在调用期间有效, DeviceIds 负责释放.
        unsafe {
            self.session
                .content
                .CreateObjectWithPropertiesOnly(&values, &mut ids.0[0])?;
        }
        self.created(ids, &raw, parent, name, None)
    }
    fn upload(
        &self,
        parent: &str,
        name: &str,
        size: u64,
        source: &mut dyn io::Read,
    ) -> io::Result<()> {
        let (raw, values) = self.properties(parent, name, Some(size))?;
        let mut out = None;
        let mut optimal = 0;
        // 仅创建新对象. 不请求可选 cookie, 数据流在本 STA 内提交或回滚.
        unsafe {
            self.session.content.CreateObjectWithPropertiesAndData(
                &values,
                &mut out,
                &mut optimal,
                std::ptr::null_mut(),
            )?;
        }
        let out = out.ok_or(io::ErrorKind::InvalidData)?;
        let mut write = || -> io::Result<()> {
            stream::send(&self.request, &out, size, optimal, source)?;
            self.check()?;
            unsafe {
                out.Commit(STGC_DEFAULT)?;
            }
            Ok(())
        };
        if let Err(err) = write() {
            // 回滚未提交的对象, 不依据名称删除任何设备项目.
            unsafe {
                out.Revert()?;
            }
            return Err(err);
        }
        let data: IPortableDeviceDataStream = out.cast()?;
        let ids = DeviceIds(vec![unsafe { data.GetObjectID()? }]);
        drop(data);
        drop(out);
        self.created(ids, &raw, parent, name, Some(size))
            .map(|_| ())
    }
}
