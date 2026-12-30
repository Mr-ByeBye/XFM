//! 仅在缩放 JPEG 时使用. 失败时让调用者按原路径交给 WIC
use super::Apartment;
use std::ffi::{c_int, c_void};
use std::ptr::NonNull;
use windows::Win32::{
    Graphics::Imaging::*,
    System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
};
use xfm_platform::PreviewBitmap;

// 对应固定版本 libjpeg-turbo 3.2.2 的 src/turbojpeg.h, Windows x64 的 size_t 为 usize
const API_VERSION: c_int = 3_002_000;
const DECOMPRESS: c_int = 1;
const BGRA: c_int = 8;
const STOP_ON_WARNING: c_int = 0;
const WIDTH: c_int = 5;
const HEIGHT: c_int = 6;
const PRECISION: c_int = 7;
const COLORSPACE: c_int = 8;
const SCAN_LIMIT: c_int = 13;
const LOSSLESS: c_int = 15;
const MAX_MEMORY: c_int = 23;
const MAX_PIXELS: c_int = 24;
const MAX_INPUT: u64 = 32 * 1024 * 1024;

#[repr(C)]
struct Scale {
    numerator: c_int,
    denominator: c_int,
}

unsafe extern "C" {
    fn tj3InitVersion(kind: c_int, version: c_int) -> *mut c_void;
    fn tj3Destroy(handle: *mut c_void);
    fn tj3Set(handle: *mut c_void, key: c_int, value: c_int) -> c_int;
    fn tj3Get(handle: *mut c_void, key: c_int) -> c_int;
    fn tj3DecompressHeader(handle: *mut c_void, data: *const u8, len: usize) -> c_int;
    fn tj3SetScalingFactor(handle: *mut c_void, scale: Scale) -> c_int;
    fn tj3Decompress8(
        handle: *mut c_void,
        data: *const u8,
        len: usize,
        out: *mut u8,
        pitch: c_int,
        format: c_int,
    ) -> c_int;
}

struct Decoder(NonNull<c_void>);
impl Drop for Decoder {
    fn drop(&mut self) {
        // 每个后台请求独占一个解码器. 出错, 返回或销毁时仅在创建线程释放一次
        unsafe { tj3Destroy(self.0.as_ptr()) }
    }
}

fn buffer(bytes: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(bytes).ok()?;
    out.resize(bytes, 0);
    Some(out)
}

pub(super) fn decode(data: &[u8], edge: u32) -> Option<PreviewBitmap> {
    if !data.starts_with(&[0xff, 0xd8, 0xff])
        || data.len() as u64 > MAX_INPUT
        || !(1..=4096).contains(&edge)
    {
        return None;
    }
    // 输入是不可变的完整切片, 读取头和解码使用同一份字节. 句柄不离开当前调用
    let decoder = Decoder(NonNull::new(unsafe {
        tj3InitVersion(DECOMPRESS, API_VERSION)
    })?);
    let h = decoder.0.as_ptr();
    let (w, height) = unsafe {
        for (key, value) in [
            (MAX_PIXELS, 100_000_000),
            (MAX_MEMORY, 256),
            (SCAN_LIMIT, 100),
            (STOP_ON_WARNING, 1),
        ] {
            if tj3Set(h, key, value) != 0 {
                return None;
            }
        }
        if tj3DecompressHeader(h, data.as_ptr(), data.len()) != 0
            || tj3Get(h, PRECISION) != 8
            || tj3Get(h, LOSSLESS) != 0
            || !matches!(tj3Get(h, COLORSPACE), 0..=2)
        {
            return None;
        }
        (
            u32::try_from(tj3Get(h, WIDTH)).ok()?,
            u32::try_from(tj3Get(h, HEIGHT)).ok()?,
        )
    };
    let major = w.max(height);
    if w.min(height) == 0
        || major > 32768
        || major <= edge
        || u64::from(w) * u64::from(height) > 100_000_000
    {
        return None;
    }
    // 取不小于所需像素的常用缩放比, 避免先缩小再放大. 大中间图仍走原来的 WIC
    let d = [8, 4, 2, 1].into_iter().find(|&d| major >= edge * d)?;
    let (sw, sh) = (w.div_ceil(d), height.div_ceil(d));
    if sw * sh > 16_777_216 {
        return None;
    }
    // TurboJPEG 对每一边向上取整, 缩放因子在分配对应输出前固定
    let scale = Scale {
        numerator: 1,
        denominator: d as c_int,
    };
    if unsafe { tj3SetScalingFactor(h, scale) } != 0 {
        return None;
    }
    let source = (w, height);
    let target = |n: u32| (n * edge / major).max(1);
    let (width, height) = (target(source.0), target(source.1));
    if (width, height) == (sw, sh) {
        let mut bgra = buffer(sw as usize * sh as usize * 4)?;
        // 无需二次缩放时直接写入最终帧. 缓冲区恰好容纳 sh 行 BGRA
        if unsafe {
            tj3Decompress8(
                h,
                data.as_ptr(),
                data.len(),
                bgra.as_mut_ptr(),
                (sw * 4) as c_int,
                BGRA,
            )
        } != 0
        {
            return None;
        }
        return Some(PreviewBitmap {
            source,
            width,
            height,
            bgra,
        });
    }
    // 直接写入 WIC 持有的中间图, 避免 CreateBitmapFromMemory 再复制整张 BGRA
    // 位图锁和解码器仅在此后台线程使用. 先释放写锁, 再交给原 Fant 缩放器
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apt = Apartment;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let bmp = factory
            .CreateBitmap(sw, sh, &GUID_WICPixelFormat32bppBGRA, WICBitmapCacheOnLoad)
            .ok()?;
        let lock = bmp
            .Lock(std::ptr::null(), WICBitmapLockWrite.0 as u32)
            .ok()?;
        let stride = lock.GetStride().ok()?;
        let mut pixels = std::ptr::null_mut();
        let mut len = 0;
        lock.GetDataPointer(&mut len, &mut pixels).ok()?;
        // 仅接受预期的紧密 BGRA 排列. sw * sh 已限制为 16777216 像素,
        // 写入期间独占此区域, 指针在 lock 释放后不再使用
        if pixels.is_null()
            || stride != sw * 4
            || len < stride * sh
            || tj3Decompress8(h, data.as_ptr(), data.len(), pixels, stride as c_int, BGRA) != 0
        {
            return None;
        }
        drop(lock);
        drop(decoder);
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&bmp, width, height, WICBitmapInterpolationModeFant)
            .ok()?;
        let mut bgra = buffer(width as usize * height as usize * 4)?;
        scaler
            .CopyPixels(std::ptr::null(), width * 4, &mut bgra)
            .ok()?;
        Some(PreviewBitmap {
            source,
            width,
            height,
            bgra,
        })
    }
}

pub(super) fn file(mut file: &std::fs::File, len: u64, edge: u32) -> Option<PreviewBitmap> {
    use std::io::Read;
    if len == 0 || len > MAX_INPUT {
        return None;
    }
    let mut data = buffer(len as usize)?;
    file.read_exact(&mut data).ok()?;
    decode(&data, edge)
}
