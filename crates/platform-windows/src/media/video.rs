//! 在隔离的媒体进程使用一张有界 BGRA 纹理, 不把 GPU 接口传给 GPUI.
use super::*;
use windows::{
    Graphics::DirectX::Direct3D11::IDirect3DSurface,
    Win32::{
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGISurface,
            },
        },
        System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface,
    },
};
pub(super) struct Surface {
    surface: IDirect3DSurface,
    ctx: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    readback: ID3D11Texture2D,
    width: u32,
    height: u32,
}
impl Surface {
    pub(super) fn new(player: &MediaPlayer) -> Result<Option<Self>> {
        let s = player.PlaybackSession()?;
        let w = s.NaturalVideoWidth()?;
        let h = s.NaturalVideoHeight()?;
        if w == 0 || h == 0 {
            return Ok(None);
        }
        let scale = (960. / w as f64).min(540. / h as f64).min(1.);
        let width = ((w as f64 * scale) as u32).max(1);
        let height = ((h as f64 * scale) as u32).max(1);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            ..Default::default()
        };
        // 描述符,接口输出槽均存活至调用返回, WinRT surface 持有底层纹理.
        unsafe {
            let mut d = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d),
                None,
                None,
            )?;
            let mut texture = None;
            let d = d.ok_or_else(windows::core::Error::empty)?;
            d.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(windows::core::Error::empty)?;
            let dx: IDXGISurface = texture.cast()?;
            let mut readback = None;
            d.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..desc
                },
                None,
                Some(&mut readback),
            )?;
            let readback = readback.ok_or_else(windows::core::Error::empty)?;
            let ctx = d.GetImmediateContext()?;
            let surface = CreateDirect3D11SurfaceFromDXGISurface(&dx)?.cast()?;
            Ok(Some(Self {
                surface,
                texture,
                readback,
                ctx,
                width,
                height,
            }))
        }
    }
    pub(super) fn capture(&self, player: &MediaPlayer) -> Result<PreviewBitmap> {
        player.CopyFrameToVideoSurface(&self.surface)?;
        let row = self.width as usize * 4;
        let mut bgra = vec![0; row * self.height as usize];
        // 两张纹理同尺寸同格式. Map 成功至 Unmap 之间按驱动返回的行间距仅读取有效像素.
        unsafe {
            self.ctx.CopyResource(&self.readback, &self.texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx
                .Map(&self.readback, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            if map.pData.is_null() || (map.RowPitch as usize) < row {
                self.ctx.Unmap(&self.readback, 0);
                return Err(windows::core::Error::empty());
            }
            for (y, out) in bgra.chunks_exact_mut(row).enumerate() {
                std::ptr::copy_nonoverlapping(
                    map.pData.cast::<u8>().add(y * map.RowPitch as usize),
                    out.as_mut_ptr(),
                    row,
                )
            }
            self.ctx.Unmap(&self.readback, 0);
        }
        for p in bgra.as_chunks_mut::<4>().0 {
            p[3] = 255
        }
        Ok(PreviewBitmap {
            width: self.width,
            height: self.height,
            source: (self.width, self.height),
            bgra,
        })
    }
}
