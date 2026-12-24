//! OLE 文件传输. 本地路径仅传内存数据, 虚拟文件和流在 MTA 中服务.
use std::{
    mem::ManuallyDrop,
    sync::{Arc, OnceLock},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, DataExchange::RegisterClipboardFormatW, Ole::*},
        UI::Shell::*,
    },
    core::{BOOL, GUID, HRESULT, Interface, Ref, Result, implement},
};
use xfm_platform::{ExportFiles, ExportItem};
mod drag;
pub(super) use drag::drag_over_other_window;
mod leases;
mod reader;
pub(crate) use leases::cleanup;

fn format(name: windows::core::PCWSTR, ty: TYMED, index: i32) -> FORMATETC {
    // 注册的是常量字符串, 系统在会话内返回同一 ID.
    FORMATETC {
        cfFormat: unsafe { RegisterClipboardFormatW(name) } as u16,
        dwAspect: DVASPECT_CONTENT.0,
        tymed: ty.0 as u32,
        lindex: index,
        ..Default::default()
    }
}
pub(super) fn formats() -> [FORMATETC; 3] {
    [
        format(CFSTR_FILEDESCRIPTORW, TYMED_HGLOBAL, -1),
        format(CFSTR_FILECONTENTS, TYMED_ISTREAM, -1),
        format(CFSTR_PREFERREDDROPEFFECT, TYMED_HGLOBAL, -1),
    ]
}
fn global(bytes: &[u8]) -> Result<STGMEDIUM> {
    Ok(STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 {
            hGlobal: crate::clipboard::medium(bytes).map_err(|_| E_OUTOFMEMORY)?,
        },
        ..Default::default()
    })
}
fn descriptors(items: &[ExportItem]) -> Result<STGMEDIUM> {
    let mut bytes = Vec::with_capacity(4 + items.len() * size_of::<FILEDESCRIPTORW>());
    bytes.extend_from_slice(&(items.len() as u32).to_le_bytes());
    for item in items {
        let mut name = [0u16; 260];
        for (i, u) in item.relative.encode_utf16().enumerate() {
            if i >= 259 || u == 0 {
                return Err(E_INVALIDARG.into());
            }
            name[i] = u;
        }
        let folder = item.entry.folder;
        let n = item.entry.bytes.unwrap_or_default();
        let mut d = FILEDESCRIPTORW {
            dwFlags: (FD_ATTRIBUTES.0
                | FD_UNICODE.0
                | FD_PROGRESSUI.0
                | if folder { 0 } else { FD_FILESIZE.0 }) as u32,
            dwFileAttributes: if folder { 16 } else { 128 },
            nFileSizeHigh: (n >> 32) as u32,
            nFileSizeLow: n as u32,
            cFileName: name,
            ..Default::default()
        };
        if let Some(t) = item
            .entry
            .modified
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|t| u64::try_from(t.as_nanos() / 100 + 116444736000000000).ok())
        {
            d.dwFlags |= FD_WRITESTIME.0 as u32;
            d.ftLastWriteTime = FILETIME {
                dwLowDateTime: t as u32,
                dwHighDateTime: (t >> 32) as u32,
            }
        }
        // FILEDESCRIPTORW 由连续的定长字段组成, 写入清零的缓冲区, 不要求目标地址对齐.
        let off = bytes.len();
        bytes.resize(off + size_of::<FILEDESCRIPTORW>(), 0);
        unsafe {
            bytes
                .as_mut_ptr()
                .add(off)
                .cast::<FILEDESCRIPTORW>()
                .write_unaligned(d)
        }
    }
    global(&bytes)
}
enum Source {
    Paths(Vec<u8>, Vec<std::path::PathBuf>),
    Virtual(Arc<dyn ExportFiles>),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Descriptors,
    Stream,
    Effect,
    ShellIds,
    Paths,
}

#[implement(IDataObject)]
struct Data {
    source: Source,
    shell_ids: OnceLock<Option<Vec<u8>>>,
    staged: OnceLock<std::result::Result<leases::Lease, HRESULT>>,
    list: OnceLock<std::result::Result<Vec<ExportItem>, HRESULT>>,
}
impl Data {
    fn new(source: Source) -> Self {
        Self {
            source,
            shell_ids: OnceLock::new(),
            staged: OnceLock::new(),
            list: OnceLock::new(),
        }
    }
    fn offered(&self, requested: Option<u16>) -> Vec<(Kind, FORMATETC)> {
        let [descriptors, stream, effect] = formats();
        let paths = (
            Kind::Paths,
            FORMATETC {
                cfFormat: CF_HDROP.0,
                ..descriptors
            },
        );
        let source = match &self.source {
            Source::Virtual(source) => source,
            Source::Paths(_, items) => {
                let mut all = vec![paths, (Kind::Effect, effect)];
                let shell = format(CFSTR_SHELLIDLIST, TYMED_HGLOBAL, -1);
                if requested.is_none_or(|id| id == shell.cfFormat)
                    && self
                        .shell_ids
                        .get_or_init(|| drag::shell_ids(items))
                        .is_some()
                {
                    all.push((Kind::ShellIds, shell));
                }
                return all;
            }
        };
        let mut all = vec![
            (Kind::Descriptors, descriptors),
            (Kind::Stream, stream),
            (Kind::Effect, effect),
        ];
        if source.compatibility() {
            all.push(paths);
        }
        all
    }
    fn provider(&self) -> Result<&Arc<dyn ExportFiles>> {
        match &self.source {
            Source::Virtual(v) => Ok(v),
            Source::Paths(..) => Err(DV_E_FORMATETC.into()),
        }
    }
    fn entries(&self) -> Result<&[ExportItem]> {
        let provider = self.provider()?;
        self.list
            .get_or_init(|| {
                provider
                    .manifest()
                    .map_err(|_| STG_E_READFAULT)
                    .and_then(|v| {
                        if v.is_empty() || v.len() > 100000 {
                            Err(E_INVALIDARG)
                        } else {
                            Ok(v)
                        }
                    })
            })
            .as_deref()
            .map_err(|e| (*e).into())
    }
    fn kind(&self, p: *const FORMATETC) -> Result<Kind> {
        // OLE 在本次调用期间持有 FORMATETC.
        let f = unsafe { p.as_ref() }.ok_or(E_POINTER)?;
        let all = self.offered(Some(f.cfFormat));
        let (kind, offered) = all
            .into_iter()
            .find(|(_, v)| v.cfFormat != 0 && v.cfFormat == f.cfFormat)
            .ok_or(DV_E_FORMATETC)?;
        if f.dwAspect != DVASPECT_CONTENT.0 {
            return Err(DV_E_DVASPECT.into());
        }
        if f.tymed & offered.tymed == 0 {
            return Err(DV_E_TYMED.into());
        }
        if f.lindex < -1 || kind != Kind::Stream && f.lindex != -1 {
            return Err(DV_E_LINDEX.into());
        }
        Ok(kind)
    }
}
#[allow(non_snake_case)]
impl IDataObject_Impl for Data_Impl {
    fn GetData(&self, p: *const FORMATETC) -> Result<STGMEDIUM> {
        match self.kind(p)? {
            Kind::Descriptors => descriptors(self.entries()?),
            Kind::Stream => {
                let list = self.entries()?;
                // 已在 kind 中验证参数, 单文件接收端有时保留 -1.
                let mut index = unsafe { (*p).lindex };
                if index == -1 && list.len() == 1 {
                    index = 0
                }
                let item = list
                    .get(index as usize)
                    .filter(|v| !v.entry.folder)
                    .ok_or(DV_E_LINDEX)?;
                let stream = reader::open(self.provider()?.clone(), item.entry.clone());
                Ok(STGMEDIUM {
                    tymed: TYMED_ISTREAM.0 as u32,
                    u: STGMEDIUM_0 {
                        pstm: ManuallyDrop::new(Some(stream)),
                    },
                    ..Default::default()
                })
            }
            Kind::Paths => {
                if let Source::Paths(bytes, _) = &self.source {
                    return global(bytes);
                }
                let provider = self.provider()?;
                let items = self.entries()?;
                let files = self
                    .staged
                    .get_or_init(|| {
                        provider
                            .stage(items)
                            .map_err(|_| STG_E_READFAULT)
                            .and_then(leases::retain)
                    })
                    .as_ref()
                    .map_err(|e| *e)?;
                global(&crate::clipboard::encode(&files.paths).map_err(|_| E_FAIL)?)
            }
            Kind::ShellIds => global(
                self.shell_ids
                    .get()
                    .and_then(|ids| ids.as_deref())
                    .ok_or(DV_E_FORMATETC)?,
            ),
            Kind::Effect => global(&DROPEFFECT_COPY.0.to_le_bytes()),
        }
    }
    fn QueryGetData(&self, p: *const FORMATETC) -> HRESULT {
        self.kind(p).map_or_else(|e| e.code(), |_| S_OK)
    }
    fn EnumFormatEtc(&self, dir: u32) -> Result<IEnumFORMATETC> {
        if dir != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        // Shell 枚举器复制格式数组, 所有 ptd 均为空.
        let formats: Vec<_> = self
            .offered(None)
            .into_iter()
            .map(|(_, format)| format)
            .collect();
        unsafe { SHCreateStdEnumFmtEtc(&formats) }
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if !out.is_null() {
            unsafe { (*out).ptd = std::ptr::null_mut() }
        }
        E_NOTIMPL
    }
    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<'_, IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}
fn git() -> Result<IGlobalInterfaceTable> {
    const TABLE: GUID = GUID::from_u128(0x00000323_0000_0000_c000_000000000046);
    // 仅从已初始化 COM 的线程调用.
    unsafe { CoCreateInstance(&TABLE, None, CLSCTX_INPROC_SERVER) }
}
fn proxy(source: Arc<dyn ExportFiles>) -> Result<IDataObject> {
    let table = git()?;
    // 保持进程 MTA 存活, 包括 IDataObject 已释放但接收端仍持有流的情况.
    static MTA: OnceLock<HRESULT> = OnceLock::new();
    MTA.get_or_init(|| unsafe { CoIncrementMTAUsage() }.map_or_else(|e| e.code(), |_| S_OK))
        .ok()?;
    let cookie = std::thread::Builder::new()
        .name("xfm-ole-export".into())
        .spawn(move || {
            // 隐式 MTA 线程仅传回 GIT cookie, 不传递原始接口.
            let data: IDataObject = Data::new(Source::Virtual(source)).into();
            unsafe { git()?.RegisterInterfaceInGlobal(&data, &IDataObject::IID) }
        })
        .map_err(|_| E_FAIL)?
        .join()
        .map_err(|_| E_FAIL)??;
    // 从本线程取得代理后立即撤销临时注册, 代理独立持有引用.
    unsafe {
        let mut ptr = std::ptr::null_mut();
        let result = table.GetInterfaceFromGlobal(cookie, &IDataObject::IID, &mut ptr);
        let revoked = table.RevokeInterfaceFromGlobal(cookie);
        result?;
        let data = IDataObject::from_raw(ptr);
        revoked?;
        Ok(data)
    }
}
type Files = Arc<dyn ExportFiles>;
thread_local! {
 static DRAG:std::cell::RefCell<Option<Files>>=const{std::cell::RefCell::new(None)};
 static CLIP:std::cell::RefCell<Option<(u32,std::sync::Weak<dyn ExportFiles>)>>=const{std::cell::RefCell::new(None)};
}
pub(super) fn current_drag() -> Option<Files> {
    DRAG.with_borrow(Clone::clone)
}
pub(super) fn clipboard() -> Option<Files> {
    CLIP.with_borrow(|slot| {
        let (seq, source) = slot.as_ref()?;
        if *seq != crate::clipboard::sequence() {
            return None;
        }
        source.upgrade()
    })
}
pub(super) fn path_data(paths: &[std::path::PathBuf]) -> Result<IDataObject> {
    // 路径数据直接编码为 CF_HDROP, 仅小选区按需提供可创建快捷方式的 Shell ID 列表
    let bytes = crate::clipboard::encode(paths).map_err(|_| E_INVALIDARG)?;
    let items = if paths.len() <= 64 {
        paths.to_vec()
    } else {
        Vec::new()
    };
    Ok(Data::new(Source::Paths(bytes, items)).into())
}

pub(super) fn drag_files(hwnd: std::num::NonZeroIsize, paths: &[std::path::PathBuf]) -> Result<()> {
    drag::run(hwnd, DROPEFFECT_COPY | DROPEFFECT_LINK, || path_data(paths))
}

pub(super) fn publish(
    source: Arc<dyn ExportFiles>,
    drag: Option<std::num::NonZeroIsize>,
) -> Result<u32> {
    if let Some(hwnd) = drag {
        let prev = DRAG.replace(Some(source.clone()));
        let result = drag::run(hwnd, DROPEFFECT_COPY, || proxy(source));
        DRAG.replace(prev);
        result?;
        return Ok(0);
    }
    let data = proxy(source.clone())?;
    // 不 Flush, 让目标按需读取, 不在退出时下载全部内容.
    unsafe {
        OleSetClipboard(&data)?;
    }
    let seq = crate::clipboard::sequence();
    CLIP.replace(Some((seq, Arc::downgrade(&source))));
    Ok(seq)
}

#[cfg(test)]
mod tests;
