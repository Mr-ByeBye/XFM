//! Windows 帧服务器. 只在私有媒体进程使用, 源由现有预览访问检查和 WPD 流提供
use super::*;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HMODULE, RECT, S_OK, WAIT_TIMEOUT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                DXGI_SHARED_RESOURCE_READ, IDXGIKeyedMutex, IDXGIResource1,
            },
        },
        Media::MediaFoundation::*,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
    },
    core::{BSTR, PCWSTR, implement, w},
};
use xfm_platform::{VideoFrame, VideoTarget};

#[implement(IMFMediaEngineNotify)]
struct Notify(Arc<AtomicBool>);
impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, detail: usize, hr: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            eprintln!("MF event {detail} {hr:x}");
            self.0.store(true, Ordering::Release);
        }
        Ok(())
    }
}

struct Foundation(HMODULE);
impl Drop for Foundation {
    fn drop(&mut self) {
        // SAFETY: 播放器及设备已先于此字段释放, 与当前工作线程的启动配对
        unsafe {
            let _ = MFShutdown();
            let _ = windows::Win32::Foundation::FreeLibrary(self.0);
        }
    }
}

struct Shared {
    texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    handle: Arc<OwnedHandle>,
}
struct Target {
    size: (u32, u32),
    dst: ID3D11Texture2D,
    shared: Option<Shared>,
    staging: Option<ID3D11Texture2D>,
}

fn fitted((w, h): (u32, u32), target: VideoTarget) -> (u32, u32) {
    let limit = if target.shared { 4096 } else { 960 };
    let round = |n: u32| n.clamp(64, limit).next_multiple_of(64).min(limit) as f64;
    let scale = (round(target.width) / w as f64)
        .min(round(target.height) / h as f64)
        .min(1.);
    let even = |n: u32| ((n as f64 * scale).round() as u32 & !1).max(2);
    (even(w), even(h))
}

impl Shared {
    fn new(device: &ID3D11Device, desc: D3D11_TEXTURE2D_DESC) -> Result<Self> {
        let mut texture = None;
        // SAFETY: 仅创建无名 NT 共享资源, 只授予读取权限. 句柄所有权交给 OwnedHandle
        unsafe {
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0
                        | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0)
                        as u32,
                    ..desc
                },
                None,
                Some(&mut texture),
            )?;
            let texture = texture.ok_or(E_FAIL)?;
            let resource: IDXGIResource1 = texture.cast()?;
            let mutex = texture.cast()?;
            let raw =
                resource.CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, PCWSTR::null())?;
            Ok(Self {
                texture,
                mutex,
                handle: Arc::new(OwnedHandle::from_raw_handle(raw.0)),
            })
        }
    }
}
impl Target {
    fn new(device: &ID3D11Device, size: (u32, u32), gpu: bool) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let (mut dst, mut staging) = (None, None);
        // SAFETY: 两张纹理同设备同规格, 仅回退路径分配可映射纹理
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut dst))?;
            let shared = if gpu {
                Some(Shared::new(device, desc)?)
            } else {
                device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Usage: D3D11_USAGE_STAGING,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        BindFlags: 0,
                        ..desc
                    },
                    None,
                    Some(&mut staging),
                )?;
                None
            };
            Ok(Self {
                size,
                dst: dst.ok_or(E_FAIL)?,
                shared,
                staging,
            })
        }
    }
    fn publish(
        &self,
        ctx: &ID3D11DeviceContext,
        source: (u32, u32),
        id: u64,
    ) -> Result<Option<VideoFrame>> {
        // SAFETY: 只在 S_OK 时持有键控互斥, 交付前释放. 忙时跳过这一帧
        if let Some(gpu) = &self.shared {
            unsafe {
                let m = &gpu.mutex;
                let status = (m.vtable().AcquireSync)(m.as_raw(), 0, 0);
                if status.0 as u32 == WAIT_TIMEOUT.0 {
                    return Ok(None);
                }
                if status != S_OK {
                    return Err(E_FAIL.into());
                }
                ctx.CopyResource(&gpu.texture, &self.dst);
                m.ReleaseSync(0)?;
            }
            return Ok(Some(VideoFrame::Texture {
                handle: gpu.handle.clone(),
                size: self.size,
                source,
                id,
            }));
        }
        let read = self.staging.as_ref().ok_or(E_FAIL)?;
        let (width, height) = self.size;
        let row = width as usize * 4;
        let mut bgra = vec![0; row * height as usize];
        // SAFETY: staging 为固定尺寸 BGRA8, 逐行复制有效像素, 所有成功 Map 都配对 Unmap
        unsafe {
            ctx.CopyResource(read, &self.dst);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(read, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            if map.pData.is_null() || (map.RowPitch as usize) < row {
                ctx.Unmap(read, 0);
                return Err(E_FAIL.into());
            }
            for (i, bytes) in bgra.chunks_exact_mut(row).enumerate() {
                std::ptr::copy_nonoverlapping(
                    map.pData.cast::<u8>().add(i * map.RowPitch as usize),
                    bytes.as_mut_ptr(),
                    row,
                );
            }
            ctx.Unmap(read, 0);
        }
        Ok(Some(VideoFrame::Bitmap(PreviewBitmap {
            width,
            height,
            source,
            bgra,
        })))
    }
}

pub(super) struct Native {
    engine: IMFMediaEngineEx,
    target: Option<Target>,
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    _manager: IMFDXGIDeviceManager,
    failed: Arc<AtomicBool>,
    fallback: bool,
    serial: u64,
    _foundation: Foundation,
    _session: Option<Box<dyn std::any::Any>>,
    _runtime: Runtime,
}
impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: 引擎仍在创建它的 MTA 线程上, 此后不再播放
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
impl Native {
    pub(super) fn open(
        stream: &IRandomAccessStream,
        mime: &str,
        session: &mut Option<Box<dyn std::any::Any>>,
    ) -> Result<Self> {
        let runtime = Runtime::new()?;
        // SAFETY: 同一媒体工作线程持有所有 COM 对象, MF 回调只读写原子标记
        unsafe {
            let module = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                let _ = windows::Win32::Foundation::FreeLibrary(module);
                return Err(e);
            }
            let foundation = Foundation(module);
            let (mut device, mut ctx) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )?;
            let device = device.ok_or(E_FAIL)?;
            let ctx = ctx.ok_or(E_FAIL)?;
            let mt: ID3D11Multithread = device.cast()?;
            let _ = mt.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(&device, token)?;
            let failed = Arc::new(AtomicBool::new(false));
            let notify: IMFMediaEngineNotify = Notify(failed.clone()).into();
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let a = attrs.ok_or(E_FAIL)?;
            a.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            a.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            a.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &a)?.cast()?;
            let mut player = Self {
                engine,
                target: None,
                device,
                ctx,
                _manager: manager,
                failed,
                fallback: false,
                serial: 0,
                _foundation: foundation,
                _session: None,
                _runtime: runtime,
            };
            let bytes = MFCreateMFByteStreamOnStreamEx(stream)?;
            let attrs: IMFAttributes = bytes.cast()?;
            attrs.SetString(&MF_BYTESTREAM_CONTENT_TYPE, &HSTRING::from(mime))?;
            player.engine.SetVolume(0.5)?;
            player.engine.SetAutoPlay(false)?;
            player
                .engine
                .SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
            player.engine.SetSourceFromByteStream(
                &bytes,
                &BSTR::from(match mime {
                    "video/webm" => "preview.webm",
                    "video/x-matroska" => "preview.mkv",
                    "video/x-msvideo" => "preview.avi",
                    "video/quicktime" => "preview.mov",
                    "video/x-ms-wmv" => "preview.wmv",
                    _ => "preview.mp4",
                }),
            )?;

            player._session = session.take();
            Ok(player)
        }
    }
    fn frame_for(&mut self, mut request: VideoTarget) -> Result<Option<VideoFrame>> {
        // SAFETY: 引擎和所有纹理在工作线程中串行使用. S_FALSE 表示没有新帧
        unsafe {
            let e = &self.engine;
            if e.IsSeeking().as_bool() {
                return Ok(None);
            }
            let (mut w, mut h) = (0, 0);
            e.GetNativeVideoSize(Some(&mut w), Some(&mut h))?;
            if w == 0 || h == 0 {
                return Ok(None);
            }
            request.shared &= !self.fallback;
            let size = fitted((w, h), request);
            let resize = self
                .target
                .as_ref()
                .is_none_or(|t| t.size != size || request.shared != t.shared.is_some());
            let mut pts = 0;
            let status = (e.vtable().base__.OnVideoStreamTick)(e.as_raw(), &mut pts);
            status.ok()?;
            if status != S_OK && !resize {
                return Ok(None);
            }
            if resize {
                self.target = Some(match Target::new(&self.device, size, request.shared) {
                    Ok(t) => t,
                    Err(_) if request.shared => {
                        self.fallback = true;
                        request.shared = false;
                        Target::new(&self.device, fitted((w, h), request), false)?
                    }
                    Err(err) => return Err(err),
                });
            }
            let dst = self.target.as_ref().ok_or(E_FAIL)?;
            let rect = RECT {
                right: dst.size.0 as i32,
                bottom: dst.size.1 as i32,
                ..Default::default()
            };
            e.TransferVideoFrame(&dst.dst, None, &rect, None)?;
            self.serial = self.serial.wrapping_add(1);
            dst.publish(&self.ctx, (w, h), self.serial)
        }
    }
}
impl Playback for Native {
    fn video_frame(&mut self, target: VideoTarget) -> io::Result<Option<VideoFrame>> {
        self.frame_for(target).map_err(io::Error::other)
    }
    fn state(&mut self) -> io::Result<PlaybackState> {
        if self.failed.load(Ordering::Acquire) {
            return Err(io::Error::other("Media Foundation playback failed"));
        }
        // SAFETY: 仅读取当前工作线程持有的引擎状态
        unsafe {
            let e = &self.engine;
            let duration = e.GetDuration();
            let duration = if duration.is_finite() {
                duration.max(0.)
            } else {
                0.
            };
            Ok(PlaybackState {
                ready: e.GetReadyState() >= 2,
                playing: !e.IsPaused().as_bool() && !e.IsEnded().as_bool(),
                position: e.GetCurrentTime().max(0.),
                duration,
                volume: e.GetVolume(),
                seekable: duration > 0. && e.GetSeekable().is_ok_and(|r| r.GetLength() > 0),
            })
        }
    }
    fn control(&mut self, cmd: MediaControl) -> io::Result<()> {
        // SAFETY: 命令串行执行, 跳转不等待异步解码
        unsafe {
            let e = &self.engine;
            match cmd {
                MediaControl::Toggle if e.IsPaused().as_bool() || e.IsEnded().as_bool() => {
                    if e.IsEnded().as_bool() {
                        e.SetCurrentTime(0.)?;
                    }
                    e.Play()?
                }
                MediaControl::Toggle | MediaControl::Pause => e.Pause()?,
                MediaControl::Seek(f) if f.is_finite() && e.GetDuration().is_finite() => e
                    .SetCurrentTimeEx(
                        f.clamp(0., 1.) * e.GetDuration().max(0.),
                        MF_MEDIA_ENGINE_SEEK_MODE_NORMAL,
                    )?,
                MediaControl::Volume(f) if f.is_finite() => e.SetVolume(f.clamp(0., 1.))?,
                _ => (),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adaptive_target_bounds_pixels_and_preserves_orientation() {
        let target = VideoTarget {
            width: 1920,
            height: 1080,
            shared: true,
        };
        assert_eq!(fitted((3840, 2160), target), (1920, 1080));
        assert_eq!(fitted((640, 360), target), (640, 360));
        assert_eq!(
            fitted(
                (3840, 2160),
                VideoTarget {
                    shared: false,
                    ..target
                }
            ),
            (960, 540)
        );
        let (w, h) = fitted((2160, 3840), target);
        assert!(w < h && h <= 1088 && w % 2 == 0 && h % 2 == 0);
    }
}
