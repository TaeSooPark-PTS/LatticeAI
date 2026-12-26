//! One picture of a monitor from Windows.Graphics.Capture.
//!
//! It reads what desktop duplication cannot: monitors with a high dynamic
//! range, turned ones, those on another graphics card and remote sessions.
//! Every picture gets a session of its own. A session left open would hand out
//! old pictures first, and Windows would frame the monitor for as long.

use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::core::{factory, Interface};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

use crate::d3d::Gpu;
use crate::display;
use crate::patches::overlap;
use crate::win::failed;

const FIRST_PICTURE: Duration = Duration::from_millis(1_000);
const POLL: Duration = Duration::from_millis(4);
const BUFFERS: i32 = 1;

/// A monitor that can be photographed.
pub(crate) struct Camera {
    gpu: Gpu,
    device: IDirect3DDevice,
    item: GraphicsCaptureItem,
}

/// A session that ends with the picture it was opened for.
struct Session {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
}

impl Session {
    fn start(camera: &Camera) -> windows::core::Result<Self> {
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &camera.device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            BUFFERS,
            camera.item.Size()?,
        )?;
        let session = pool.CreateCaptureSession(&camera.item)?;
        let started = Self { pool, session };
        let _ = started.session.SetIsCursorCaptureEnabled(false);
        let _ = started.session.SetIsBorderRequired(false);
        started.session.StartCapture()?;
        Ok(started)
    }

    fn first(&self) -> HarnessResult<Direct3D11CaptureFrame> {
        let deadline = Instant::now() + FIRST_PICTURE;
        loop {
            if let Ok(frame) = self.pool.TryGetNextFrame() {
                return Ok(frame);
            }
            if Instant::now() >= deadline {
                return Err(HarnessError::backend(
                    "windows",
                    "the monitor delivers no picture",
                    true,
                ));
            }
            thread::sleep(POLL);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

impl Camera {
    pub(crate) fn open(display: u32) -> HarnessResult<Self> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err(HarnessError::unsupported(
                "capturing this monitor before Windows 10 version 1903",
            ));
        }
        let gpu = Gpu::open(None)?;
        let card: IDXGIDevice = gpu.device.cast().map_err(failed("use the graphics card"))?;
        // SAFETY: The call only wraps the device, which it keeps alive itself.
        let device = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&card) }
            .and_then(|device| device.cast())
            .map_err(failed("share the graphics card"))?;
        let monitor = display::handle(display)?;
        let item = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            // SAFETY: The monitor was just listed, and a stale handle gives an error.
            .and_then(|items| unsafe { items.CreateForMonitor(monitor) })
            .map_err(failed("open the monitor for pictures"))?;
        Ok(Self { gpu, device, item })
    }

    /// `part` of the monitor as it looks now. `size` is what the monitor measures.
    pub(crate) fn picture(&self, part: PixelRect, size: (u32, u32)) -> HarnessResult<Frame> {
        let session = Session::start(self).map_err(failed("photograph the monitor"))?;
        let frame = session.first()?;
        let read = self.read(&frame, part, size);
        let _ = frame.Close();
        read
    }

    fn read(
        &self,
        frame: &Direct3D11CaptureFrame,
        part: PixelRect,
        size: (u32, u32),
    ) -> HarnessResult<Frame> {
        let texture: ID3D11Texture2D = frame
            .Surface()
            .and_then(|surface| surface.cast::<IDirect3DDxgiInterfaceAccess>())
            // SAFETY: The interface hands out the texture behind the surface, which `frame` keeps alive.
            .and_then(|surface| unsafe { surface.GetInterface() })
            .map_err(failed("read the picture"))?;
        let mut shape = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: The out-pointer is writable.
        unsafe { texture.GetDesc(&mut shape) };
        let bounds = PixelRect {
            x: 0,
            y: 0,
            width: shape.Width,
            height: shape.Height,
        };
        if (shape.Width, shape.Height) != size || overlap(part, bounds) != Some(part) {
            return Err(HarnessError::backend(
                "windows",
                "the monitor changed its size",
                true,
            ));
        }
        self.gpu.read(&texture, part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{monitors, PerMonitor};

    #[test]
    #[ignore = "photographs the live desktop"]
    fn every_monitor_can_be_photographed_without_the_cheap_way() {
        let _aware = PerMonitor::enter().expect("pixels");
        for monitor in monitors().expect("monitors") {
            let size = (monitor.bounds.width, monitor.bounds.height);
            let part = PixelRect {
                x: 8,
                y: 16,
                width: size.0 / 2,
                height: size.1 / 2,
            };
            let camera = Camera::open(monitor.id).expect("camera");
            for _ in 0..3 {
                let frame = camera.picture(part, size).expect("picture");
                assert_eq!((frame.width, frame.height), (part.width, part.height));
                assert!(frame.rgba.iter().any(|part| *part != frame.rgba[0]));
            }
            let changed = camera.picture(part, (size.0 + 1, size.1));
            assert!(changed.is_err(), "a monitor of another size is not read");
        }
    }
}
