//! XFM: 只在渲染线程打开同一 GPU 上的共享纹理, 不等待解码器
use super::directx_renderer::DirectXRendererDevices;
use anyhow::{Context, Result, ensure};
use crate::{
    AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, DevicePixels, PaintSurface,
    PolychromeSprite, TileId,
};
use std::{
    os::windows::io::{AsRawHandle, OwnedHandle},
    sync::Arc,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, S_OK, WAIT_TIMEOUT},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIKeyedMutex},
        },
    },
    core::Interface,
};

pub(crate) fn sprite(frame: &PaintSurface) -> PolychromeSprite {
    let (w, h) = frame.dimensions;
    PolychromeSprite {
        order: frame.order,
        pad: 0,
        grayscale: false,
        opacity: 1.,
        bounds: frame.bounds,
        content_mask: frame.content_mask.clone(),
        corner_radii: Default::default(),
        tile: AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Polychrome,
            },
            tile_id: TileId(0),
            padding: 0,
            bounds: Bounds::new(
                Default::default(),
                crate::size(DevicePixels(w as _), DevicePixels(h as _)),
            ),
        },
    }
}

pub(crate) struct Texture {
    handle: Arc<OwnedHandle>,
    input: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    local: ID3D11Texture2D,
    view: [Option<ID3D11ShaderResourceView>; 1],
    last: Option<u64>,
    misses: u8,
}

impl Texture {
    fn open(d: &DirectXRendererDevices, frame: &PaintSurface) -> Result<Self> {
        let device: ID3D11Device1 = d.device.cast()?;
        // SAFETY: Arc 持有父进程复制出的 NT 句柄, GetDesc 后核对资源布局才复制
        unsafe {
            let input: ID3D11Texture2D =
                device.OpenSharedResource1(HANDLE(frame.texture.as_raw_handle()))?;
            let mutex = input.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            input.GetDesc(&mut desc);
            ensure!(
                (desc.Width, desc.Height) == frame.dimensions
                    && desc.Width <= 4096
                    && desc.Height <= 4096
                    && desc.MipLevels == 1
                    && desc.ArraySize == 1
                    && desc.SampleDesc.Count == 1
                    && desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM,
                "invalid video surface"
            );
            desc.MiscFlags = 0;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
            let (mut local, mut view) = (None, None);
            device.CreateTexture2D(&desc, None, Some(&mut local))?;
            let local = local.context("missing video texture")?;
            device.CreateShaderResourceView(&local, None, Some(&mut view))?;
            Ok(Self {
                handle: frame.texture.clone(),
                input,
                mutex,
                local,
                view: [view],
                last: None,
                misses: 0,
            })
        }
    }

    pub(crate) fn update<'a>(
        cache: &'a mut Option<Self>,
        d: &DirectXRendererDevices,
        frame: &PaintSurface,
    ) -> Result<Option<&'a [Option<ID3D11ShaderResourceView>]>> {
        if cache
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(&old.handle, &frame.texture))
        {
            *cache = Some(Self::open(d, frame)?);
        }
        let texture = cache.as_mut().context("missing texture")?;
        if texture.last != Some(frame.frame_id) {
            // SAFETY: WAIT_TIMEOUT 和 WAIT_ABANDONED 都是非负 HRESULT, 只有 S_OK 表示持锁
            // 忙时继续显示上一次的 GPU 副本, 不在 UI 线程等待
            let m = &texture.mutex;
            unsafe {
                let status = (m.vtable().AcquireSync)(m.as_raw(), 0, 0);
                if status == S_OK {
                    d.device_context
                        .CopyResource(&texture.local, &texture.input);
                    m.ReleaseSync(0)?;
                    texture.last = Some(frame.frame_id);
                    texture.misses = 0;
                } else {
                    texture.misses += 1;
                    ensure!(
                        status.0 as u32 == WAIT_TIMEOUT.0 && texture.misses < 8,
                        "video mutex {status:?}"
                    );
                }
            }
        }
        Ok(texture.last.map(|_| texture.view.as_slice()))
    }
}
