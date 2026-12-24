//! Textures on the graphics card and the way back into memory.

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIAdapter1};

use crate::win::failed;

/// A graphics device used by one thread.
pub(crate) struct Gpu {
    pub(crate) device: ID3D11Device,
    context: ID3D11DeviceContext,
}

fn region(rect: PixelRect) -> D3D11_BOX {
    let (left, top) = (rect.x.max(0) as u32, rect.y.max(0) as u32);
    D3D11_BOX {
        left,
        top,
        front: 0,
        right: left + rect.width,
        bottom: top + rect.height,
        back: 1,
    }
}

impl Gpu {
    /// Opens `adapter`. Without one it takes the first card, or draws on the
    /// processor where there is none, as in many virtual machines.
    pub(crate) fn open(adapter: Option<&IDXGIAdapter1>) -> HarnessResult<Self> {
        let adapter: Option<IDXGIAdapter> = adapter.map(|card| card.clone().into());
        let opened = match &adapter {
            Some(_) => Self::create(adapter.as_ref(), D3D_DRIVER_TYPE_UNKNOWN),
            None => Self::create(None, D3D_DRIVER_TYPE_HARDWARE)
                .or_else(|_| Self::create(None, D3D_DRIVER_TYPE_WARP)),
        };
        opened.map_err(failed("open the graphics device"))
    }

    fn create(
        adapter: Option<&IDXGIAdapter>,
        kind: D3D_DRIVER_TYPE,
    ) -> windows::core::Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: Both out-pointers are writable, and the adapter outlives the call.
        unsafe {
            D3D11CreateDevice(
                adapter,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }?;
        device
            .zip(context)
            .map(|(device, context)| Self { device, context })
            .ok_or_else(windows::core::Error::empty)
    }

    fn texture(
        &self,
        (width, height): (u32, u32),
        usage: D3D11_USAGE,
        access: u32,
    ) -> HarnessResult<ID3D11Texture2D> {
        let shape = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: usage,
            CPUAccessFlags: access,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: The description is complete and the out-pointer is writable.
        unsafe {
            self.device
                .CreateTexture2D(&shape, None, Some(&mut texture))
        }
        .map_err(failed("reserve graphics memory"))?;
        texture.ok_or_else(|| HarnessError::backend("windows", "no graphics memory", true))
    }

    /// A picture that stays on the graphics card.
    pub(crate) fn canvas(&self, size: (u32, u32)) -> HarnessResult<ID3D11Texture2D> {
        self.texture(size, D3D11_USAGE_DEFAULT, 0)
    }

    /// Copies `rect` of one picture to the same place of another.
    pub(crate) fn copy(&self, from: &ID3D11Texture2D, to: &ID3D11Texture2D, rect: PixelRect) {
        let part = region(rect);
        // SAFETY: Both textures belong to this device, and the callers keep `rect` inside both of them.
        unsafe {
            self.context
                .CopySubresourceRegion(to, 0, part.left, part.top, 0, from, 0, Some(&part));
        }
    }

    /// Brings `rect` of a picture into memory, and nothing else of it.
    pub(crate) fn read(&self, from: &ID3D11Texture2D, rect: PixelRect) -> HarnessResult<Frame> {
        let staging = self.texture(
            (rect.width, rect.height),
            D3D11_USAGE_STAGING,
            D3D11_CPU_ACCESS_READ.0 as u32,
        )?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: The staging texture has exactly the size of `rect`, `mapped` is writable, and the memory it names is read before it is unmapped.
        unsafe {
            self.context
                .CopySubresourceRegion(&staging, 0, 0, 0, 0, from, 0, Some(&region(rect)));
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(failed("read the screen"))?;
            let stride = mapped.RowPitch as usize;
            let bytes = std::slice::from_raw_parts(
                mapped.pData.cast::<u8>(),
                stride * rect.height as usize,
            );
            let frame = Frame::from_bgra(rect.width, rect.height, stride, bytes);
            self.context.Unmap(&staging, 0);
            frame
        }
    }
}
