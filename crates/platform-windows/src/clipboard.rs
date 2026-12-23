use std::{
    ffi::OsString,
    io,
    num::NonZeroIsize,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::*,
            Memory::{
                GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
            },
            Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE},
        },
    },
    core::w,
};
use xfm_platform::ClipboardFiles;

const FILES: u32 = CF_HDROP.0 as u32;
const MAX: usize = 64 * 1024 * 1024;
const HEADER: usize = 20;
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        xfm_core::tr("系统剪贴板没有可用的文件列表"),
    )
}

pub(super) fn encode(paths: &[PathBuf]) -> io::Result<Vec<u8>> {
    if paths.is_empty() {
        return Err(invalid());
    }
    // DROPFILES 的固定 20 字节头, pFiles 是相对偏移, fWide 为 TRUE
    let mut data = vec![0; HEADER];
    data[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    data[16] = 1;
    for path in paths {
        if !path.is_absolute() {
            return Err(invalid());
        }
        for ch in path.as_os_str().encode_wide() {
            if ch == 0 || data.len() > MAX - 6 {
                return Err(invalid());
            }
            data.extend(ch.to_le_bytes());
        }
        data.extend([0, 0]);
    }
    data.extend([0, 0]);
    Ok(data)
}

pub(super) fn decode(bytes: &[u8]) -> io::Result<Vec<PathBuf>> {
    if bytes.len() < HEADER || bytes.len() > MAX || bytes[16..20] == [0; 4] {
        return Err(invalid());
    }
    let offset = u32::from_le_bytes(bytes[..4].try_into().map_err(|_| invalid())?) as usize;
    if offset < HEADER || !offset.is_multiple_of(2) {
        return Err(invalid());
    }
    let mut paths = Vec::new();
    let mut path = Vec::new();
    for pair in bytes.get(offset..).ok_or_else(invalid)?.as_chunks::<2>().0 {
        let ch = u16::from_le_bytes([pair[0], pair[1]]);
        if ch != 0 {
            path.push(ch);
            continue;
        }
        if path.is_empty() {
            return if paths.is_empty() {
                Err(invalid())
            } else {
                Ok(paths)
            };
        }
        let file = PathBuf::from(OsString::from_wide(&path));
        if !file.is_absolute() || file.file_name().is_none() {
            return Err(invalid());
        }
        paths.push(file);
        path.clear();
    }
    Err(invalid())
}

struct Open;
fn open_error(error: windows::core::Error) -> io::Error {
    // windows-rs 直接转 io::Error 会保留 HRESULT, 不能按 Win32 错误码 5 匹配.
    if error.code() == windows::Win32::Foundation::E_ACCESSDENIED {
        io::Error::new(io::ErrorKind::WouldBlock, error)
    } else {
        error.into()
    }
}
impl Open {
    fn snapshot(expected: u32) -> io::Result<Self> {
        // 仅读取子进程可短暂等待 rdpclip 提交新数据. 写入和窗口线程不在这里等待.
        for _ in 0..6 {
            match Self::new(None) {
                Ok(open) => {
                    check_sequence(expected, sequence())?;
                    return Ok(open);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(16))
                }
                Err(e) => return Err(e),
            }
        }
        let open = Self::new(None)?;
        check_sequence(expected, sequence())?;
        Ok(open)
    }
    fn new(hwnd: Option<NonZeroIsize>) -> io::Result<Self> {
        // 在打开它的线程同步使用, 不跨事件循环保留剪贴板
        unsafe {
            OpenClipboard(hwnd.map(|h| HWND(h.get() as *mut _))).map_err(open_error)?;
        }
        Ok(Self)
    }
    fn read(&self, format: u32) -> io::Result<Vec<u8>> {
        // 打开期间系统拥有数据. 仅在锁定后按实际分配长度复制, 不释放系统句柄
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format)?.0);
            let size = GlobalSize(memory);
            if size == 0 || size > MAX {
                return Err(invalid());
            }
            let ptr = GlobalLock(memory);
            if ptr.is_null() {
                return Err(io::Error::last_os_error());
            }
            let value = std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec();
            let _ = GlobalUnlock(memory);
            Ok(value)
        }
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}
pub(super) fn medium(bytes: &[u8]) -> io::Result<HGLOBAL> {
    Ok(std::mem::ManuallyDrop::new(Owned::new(bytes)?).0)
}
struct Owned(HGLOBAL);
impl Owned {
    fn new(bytes: &[u8]) -> io::Result<Self> {
        Self::with_prefix(&[], bytes)
    }
    fn with_prefix(prefix: &[u8], bytes: &[u8]) -> io::Result<Self> {
        let len = prefix.len().checked_add(bytes.len()).ok_or_else(invalid)?;
        // 只有成功交给剪贴板后才转移所有权
        unsafe {
            let data = Self(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len)?);
            let ptr = GlobalLock(data.0);
            if ptr.is_null() {
                return Err(io::Error::last_os_error());
            }
            let ptr = ptr.cast::<u8>();
            std::ptr::copy_nonoverlapping(prefix.as_ptr(), ptr, prefix.len());
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.add(prefix.len()), bytes.len());
            let _ = GlobalUnlock(data.0);
            Ok(data)
        }
    }
    fn publish(self, _open: &Open, format: u32) -> io::Result<()> {
        unsafe {
            SetClipboardData(format, Some(HANDLE(self.0.0)))?;
        }
        std::mem::forget(self);
        Ok(())
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}

pub(super) fn sequence() -> u32 {
    // 只查询系统剪贴板的版本, 不打开或读取内容
    unsafe { GetClipboardSequenceNumber() }
}
pub(super) fn check_sequence(expected: u32, current: u32) -> io::Result<()> {
    if expected == 0 || expected != current {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            xfm_core::tr("剪贴板已更改, 请重新粘贴"),
        ));
    }
    Ok(())
}

fn write_one(owner: NonZeroIsize, format: u32, data: Owned) -> io::Result<()> {
    write_checked(owner, format, data, None)
}
fn write_checked(
    owner: NonZeroIsize,
    format: u32,
    data: Owned,
    expected: Option<u32>,
) -> io::Result<()> {
    let open = Open::new(Some(owner))?;
    // 取得剪贴板的独占访问后再比较, 避免后台准备选区期间覆盖用户新复制的内容
    if expected.is_some_and(|old| old != sequence()) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    // 完整内存块准备好且剪贴板独占成功后才替换内容
    unsafe { EmptyClipboard()? };
    data.publish(&open, format)
}

fn unicode_text(text: &std::ffi::OsStr) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len().saturating_mul(2).saturating_add(2).min(MAX));
    for c in text.encode_wide() {
        if c == 0 || bytes.len() > MAX - 4 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        bytes.extend(c.to_le_bytes());
    }
    bytes.extend([0, 0]);
    Ok(bytes)
}
pub(super) fn set_text(owner: NonZeroIsize, text: &str, expected: Option<u32>) -> io::Result<()> {
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let data = Owned::new(&unicode_text(text.as_ref())?)?;
    write_checked(owner, CF_UNICODETEXT.0.into(), data, expected)
}
pub(super) fn set_path(owner: NonZeroIsize, path: &std::path::Path) -> io::Result<()> {
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    write_one(
        owner,
        CF_UNICODETEXT.0.into(),
        Owned::new(&unicode_text(path.as_os_str())?)?,
    )
}

// HGLOBAL 属于进程堆, 构造后已解除 GlobalLock. 仅独占转移给窗口线程,
// 没有跨线程指针借用. 取消请求时仍由 Owned 释放未发布的数据.
struct Bitmap(Owned);
unsafe impl Send for Bitmap {}

impl xfm_platform::PreparedBitmap for Bitmap {
    fn publish(self: Box<Self>, owner: NonZeroIsize) -> io::Result<()> {
        use windows::Win32::System::Ole::CF_DIBV5;
        write_one(owner, CF_DIBV5.0.into(), self.0)
    }
}

fn bitmap_header(w: u32, h: u32, len: usize) -> io::Result<[u8; 124]> {
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) || len != (w * h * 4) as usize {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // BITMAPV5HEADER 使用负高度, 行顺序,透明通道与预览的 BGRA8 一致
    let mut header = [0; 124];
    for (offset, n) in [
        (0, 124),
        (4, w),
        (8, (-(h as i32)) as u32),
        (12, 1 | (32 << 16)),
        (16, 3), // BI_BITFIELDS
        (20, len as u32),
        (40, 0x00ff0000),
        (44, 0x0000ff00),
        (48, 0x000000ff),
        (52, 0xff000000),
        (56, 0x73524742), // LCS_sRGB
        (108, 4),         // LCS_GM_IMAGES
    ] {
        header[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
    }
    Ok(header)
}

pub(super) fn prepare_bitmap(
    w: u32,
    h: u32,
    bgra: &[u8],
) -> io::Result<Box<dyn xfm_platform::PreparedBitmap>> {
    let header = bitmap_header(w, h, bgra.len())?;
    Ok(Box::new(Bitmap(Owned::with_prefix(&header, bgra)?)))
}

// 仅发布私有标记. 设备 ID 和选择留在 XFM, 不把虚拟对象伪装成 CF_HDROP 路径.
pub(super) fn device_copy(owner: NonZeroIsize) -> io::Result<u32> {
    // 固定格式名, 剪贴板独占期间发布并记录序号.
    let format = unsafe { RegisterClipboardFormatW(w!("XFM.PortableSelection.1")) };
    if format == 0 {
        return Err(io::Error::last_os_error());
    }
    let data = Owned::new(&[1, 0, 0, 0])?;
    let open = Open::new(Some(owner))?;
    unsafe {
        EmptyClipboard()?;
    }
    data.publish(&open, format)?;
    let seq = sequence();
    if seq == 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(seq)
}
fn effect_format() -> io::Result<u32> {
    let id = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) };
    if id == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(id)
    }
}
pub(super) fn set(
    hwnd: NonZeroIsize,
    paths: &[PathBuf],
    cut: bool,
    expected_sequence: Option<u32>,
) -> io::Result<u32> {
    let files = Owned::new(&encode(paths)?)?;
    let format = effect_format()?;
    let effect = if cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    let flag = Owned::new(&effect.0.to_le_bytes())?;
    // 仅 OpenClipboard 失败且尚未改写任何内容时允许窗口延后重试.
    let open = Open::new(Some(hwnd))?;
    // 异步准备文件期间用户可能已复制别的内容. 独占剪贴板后再比对, 避免检查与清空之间的竞争.
    if let Some(expected) = expected_sequence {
        check_sequence(expected, sequence())?;
    }
    unsafe {
        EmptyClipboard()?;
    }
    flag.publish(&open, format)?;
    files.publish(&open, FILES)?;
    // 在剪贴板仍由本线程打开时读取序号, 用于识别来自当前窗口的剪切
    Ok(unsafe { GetClipboardSequenceNumber() })
}
fn is_cut(bytes: &[u8]) -> io::Result<bool> {
    let flag = u32::from_le_bytes(
        bytes
            .get(..4)
            .ok_or_else(invalid)?
            .try_into()
            .map_err(|_| invalid())?,
    );
    // 只有明确标为移动时才显示移动确认, 多种操作并存时采用复制
    Ok(flag == DROPEFFECT_MOVE.0)
}
pub(super) fn get(expected: u32) -> io::Result<ClipboardFiles> {
    let format = effect_format()?;
    let open = Open::snapshot(expected)?;
    if unsafe { IsClipboardFormatAvailable(FILES) }.is_err() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            xfm_core::tr("系统剪贴板没有可用的文件列表"),
        ));
    }
    let paths = decode(&open.read(FILES)?)?;
    let cut = if unsafe { IsClipboardFormatAvailable(format) }.is_ok() {
        is_cut(&open.read(format)?)?
    } else {
        false
    };
    Ok(ClipboardFiles {
        paths,
        cut,
        sequence: unsafe { GetClipboardSequenceNumber() },
    })
}

// 仅取虚拟文件清单, FileContents 要在关闭剪贴板后由同一 STA 向 IDataObject 分项请求.
pub(super) fn descriptors(expected: u32) -> io::Result<Option<(u32, Vec<u8>)>> {
    let id = u32::from(crate::exchange::formats()[0].cfFormat);
    let open = Open::snapshot(expected)?;
    // SAFETY: 仅检查已注册的系统格式, 获取的内存由 Open::read 在独占期间复制.
    if id == 0 || unsafe { IsClipboardFormatAvailable(id) }.is_err() {
        return Ok(None);
    }
    let raw = open.read(id)?;
    Ok(Some((sequence(), raw)))
}
pub(super) fn has_descriptors() -> bool {
    let id = u32::from(crate::exchange::formats()[0].cfFormat);
    // SAFETY: 只检查当前窗口站的格式, 不打开剪贴板或请求内容.
    id != 0 && unsafe { IsClipboardFormatAvailable(id) }.is_ok()
}
pub(super) fn clear(hwnd: NonZeroIsize, sequence: u32) -> io::Result<()> {
    let _open = Open::new(Some(hwnd))?;
    // 任务执行期间可能已复制了其他内容, 此时保留新剪贴板
    if sequence != 0 && unsafe { GetClipboardSequenceNumber() } == sequence {
        unsafe {
            EmptyClipboard()?;
        }
    }
    Ok(())
}

// 部分截图工具仅提供 CF_DIB, 在原有位图前补齐 BMP 文件头
pub(super) fn content(expected: u32) -> io::Result<(u32, Vec<u8>)> {
    use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
    let open = Open::snapshot(expected)?;
    for (tag, name) in [
        (3, w!("PNG")),
        (4, w!("GIF")),
        (5, w!("JFIF")),
        (6, w!("image/svg+xml")),
    ] {
        // 仅在剪贴板打开期间复制系统提供的字节
        let id = unsafe { RegisterClipboardFormatW(name) };
        if id != 0 && unsafe { IsClipboardFormatAvailable(id) }.is_ok() {
            let mut out = vec![tag];
            out.extend(open.read(id)?);
            return Ok((sequence(), out));
        }
    }
    if let Ok(dib) = open.read(CF_DIB.0.into())
        && let Some(mut bmp) = dib_to_bmp(&dib)
    {
        bmp.insert(0, 7);
        return Ok((sequence(), bmp));
    }
    let id = u32::from(CF_UNICODETEXT.0);
    if unsafe { IsClipboardFormatAvailable(id) }.is_ok() {
        let raw = open.read(id)?;
        let words: Vec<_> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .take_while(|v| *v != 0)
            .collect();
        let mut out = vec![8];
        out.extend_from_slice(String::from_utf16_lossy(&words).as_bytes());
        return Ok((sequence(), out));
    }
    Ok((sequence(), vec![0]))
}

fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let word = |n: usize| Some(u32::from_le_bytes(dib.get(n..n + 4)?.try_into().ok()?));
    let head = word(0)? as usize;
    let width = word(4)? as i32;
    let height = (word(8)? as i32).unsigned_abs() as usize;
    let bits = usize::from(u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?));
    let compression = word(16)?;
    if !matches!(head, 40 | 52 | 56 | 108 | 124)
        || width <= 0
        || height == 0
        || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32)
        || !matches!(compression, 0 | 3)
        || dib.len() > MAX
    {
        return None;
    }
    let colors = match word(32)? as usize {
        0 if bits <= 8 => 1 << bits,
        n => n,
    };
    let masks = if head == 40 && compression == 3 {
        12
    } else {
        0
    };
    let offset = head + masks + colors.checked_mul(4)?;
    let stride = (width as usize * bits).div_ceil(32) * 4;
    if offset.checked_add(stride.checked_mul(height)?)? > dib.len() {
        return None;
    }
    let mut out = Vec::with_capacity(14 + dib.len());
    out.extend(b"BM");
    out.extend(((14 + dib.len()) as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(((14 + offset) as u32).to_le_bytes());
    out.extend(dib);
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_export_is_utf16_terminated_and_rejects_embedded_nul() {
        let src = "01234\t中文\r\n𠮷";
        let bytes = unicode_text(src.as_ref()).unwrap();
        let encoded: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        assert_eq!(
            encoded,
            src.encode_utf16().chain(Some(0)).collect::<Vec<_>>()
        );
        assert!(unicode_text("a\0b".as_ref()).is_err());
    }
    #[test]
    fn preview_bitmap_roundtrip_preserves_top_down_order_and_alpha() {
        let mut dib = super::bitmap_header(1, 2, 8).unwrap().to_vec();
        let colors = [0, 0, 255, 192, 255, 0, 0, 255];
        dib.extend_from_slice(&colors);
        let bmp = super::dib_to_bmp(&dib).unwrap();
        let img = crate::preview::decode(&bmp, 16).unwrap();
        assert_eq!((img.width, img.height), (1, 2));
        assert_eq!(img.bgra, colors);
        drop(super::prepare_bitmap(1, 2, &colors).unwrap());
        assert!(super::bitmap_header(0, 1, 0).is_err());
        assert!(super::bitmap_header(1, 2, 7).is_err());
        assert!(super::bitmap_header(4097, 1, 4097 * 4).is_err());
    }
    #[test]
    fn bitmap_clipboard_checks_extent_and_pixel_offset() {
        let mut dib = [0u8; 44];
        dib[0] = 40;
        dib[4] = 1;
        dib[8] = 1;
        dib[12] = 1;
        dib[14] = 24;
        let bmp = super::dib_to_bmp(&dib).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(bmp[10], 54);
        assert!(super::dib_to_bmp(&dib[..43]).is_none());
        dib[4] = 16;
        assert!(super::dib_to_bmp(&dib).is_none());
    }

    use super::*;
    #[test]
    fn temporary_contention_is_only_reported_for_open_access_denied() {
        use windows::Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG};
        assert_eq!(
            open_error(E_ACCESSDENIED.into()).kind(),
            io::ErrorKind::WouldBlock
        );
        assert_ne!(
            open_error(E_INVALIDARG.into()).kind(),
            io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn only_explicit_move_is_cut() {
        assert!(is_cut(&DROPEFFECT_MOVE.0.to_le_bytes()).unwrap());
        assert!(!is_cut(&DROPEFFECT_COPY.0.to_le_bytes()).unwrap());
        assert!(!is_cut(&(DROPEFFECT_MOVE.0 | DROPEFFECT_COPY.0).to_le_bytes()).unwrap());
        assert!(is_cut(&[2]).is_err());
    }
    #[test]
    fn file_list_round_trip_and_invalid_input() {
        let paths = vec![
            PathBuf::from(r"D:\中文 空格\file.txt"),
            PathBuf::from(r"\\nas\share\B"),
        ];
        let mut bytes = encode(&paths).unwrap();
        assert_eq!(decode(&bytes).unwrap(), paths);
        assert!(decode(&bytes[..bytes.len() - 2]).is_err());
        // 用真实 Shell 解析器验证布局, 无需覆盖桌面剪贴板
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
        let memory = Owned::new(&bytes).unwrap();
        let drop = HDROP(memory.0.0);
        // memory 在查询结束前保持有效, buf 由 Windows 按切片长度写入
        unsafe {
            assert_eq!(DragQueryFileW(drop, u32::MAX, None), 2);
            for (index, path) in paths.iter().enumerate() {
                let mut buf = [0; 256];
                let len = DragQueryFileW(drop, index as u32, Some(&mut buf));
                assert_eq!(OsString::from_wide(&buf[..len as usize]), path.as_os_str());
            }
        }
        bytes[0] = 21;
        assert!(decode(&bytes).is_err());
        bytes[0] = 250;
        assert!(decode(&bytes).is_err());
        assert!(encode(&[PathBuf::from("../foo")]).is_err());
    }
}
