//! A copy of one monitor that is kept current with what changed on it.

use std::time::{Duration, Instant};

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_harness_api::HarnessError;
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
};
use windows::Win32::Graphics::Dxgi::*;

use crate::d3d::Gpu;
use crate::patches::patches;
use crate::win::{failed, pixels, text};

const FIRST_IMAGE: Duration = Duration::from_millis(500);
const STEP_MS: u32 = 50;
/// How many images are taken over before the newest one is good enough.
const CATCH_UP: u32 = 4;

/// Why a monitor cannot be copied this way.
#[derive(Debug)]
pub(crate) enum Blocked {
    /// It has to be captured another way.
    Unfit(&'static str),
    /// The desktop changed. Opening it again may work.
    Lost,
    Failed(HarnessError),
}

impl From<HarnessError> for Blocked {
    fn from(error: HarnessError) -> Self {
        Self::Failed(error)
    }
}

fn blocked(error: windows::core::Error) -> Blocked {
    match error.code() {
        DXGI_ERROR_ACCESS_LOST
        | DXGI_ERROR_DEVICE_REMOVED
        | DXGI_ERROR_DEVICE_RESET
        | DXGI_ERROR_INVALID_CALL => Blocked::Lost,
        DXGI_ERROR_UNSUPPORTED => Blocked::Unfit("this graphics card does not copy the monitor"),
        DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => Blocked::Unfit("too many programs copy this monitor"),
        DXGI_ERROR_SESSION_DISCONNECTED => Blocked::Unfit("the desktop is not connected"),
        _ => Blocked::Failed(failed("copy the monitor")(error)),
    }
}

/// An image that Windows holds until it is given back.
struct Acquired<'a> {
    duplication: &'a IDXGIOutputDuplication,
    image: ID3D11Texture2D,
    info: DXGI_OUTDUPL_FRAME_INFO,
}

impl<'a> Acquired<'a> {
    /// The next image, or nothing when nothing changed within `wait`.
    fn next(
        duplication: &'a IDXGIOutputDuplication,
        wait: u32,
    ) -> Result<Option<Self>, windows::core::Error> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: Both out-pointers are writable, and a success is always paired with ReleaseFrame below.
        let taken = unsafe { duplication.AcquireNextFrame(wait, &mut info, &mut resource) };
        match taken {
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            taken => taken?,
        }
        let image = resource
            .ok_or_else(windows::core::Error::empty)
            .and_then(|resource| resource.cast());
        match image {
            Ok(image) => Ok(Some(Self {
                duplication,
                image,
                info,
            })),
            Err(error) => {
                // SAFETY: The image was acquired above and is given back once.
                let _ = unsafe { duplication.ReleaseFrame() };
                Err(error)
            }
        }
    }

    fn is_new(&self) -> bool {
        self.info.LastPresentTime != 0
    }

    /// What moved and what was drawn since the image before.
    fn changed(&self, bounds: PixelRect) -> Result<Vec<PixelRect>, windows::core::Error> {
        let bytes = self.info.TotalMetadataBufferSize;
        if bytes == 0 {
            return Ok(vec![bounds]);
        }
        let mut moves =
            vec![DXGI_OUTDUPL_MOVE_RECT::default(); fitting::<DXGI_OUTDUPL_MOVE_RECT>(bytes)];
        let mut drawn = vec![RECT::default(); fitting::<RECT>(bytes)];
        let (mut moved_bytes, mut drawn_bytes) = (0u32, 0u32);
        // SAFETY: Each buffer is writable for the size given, which covers the whole record of this image.
        unsafe {
            self.duplication.GetFrameMoveRects(
                size_of_val(moves.as_slice()) as u32,
                moves.as_mut_ptr(),
                &mut moved_bytes,
            )?;
            self.duplication.GetFrameDirtyRects(
                size_of_val(drawn.as_slice()) as u32,
                drawn.as_mut_ptr(),
                &mut drawn_bytes,
            )?;
        }
        let moved: Vec<PixelRect> = moves
            .iter()
            .take(moved_bytes as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>())
            .map(|moved| pixels(moved.DestinationRect))
            .collect();
        let drawn: Vec<PixelRect> = drawn
            .iter()
            .take(drawn_bytes as usize / size_of::<RECT>())
            .map(|rect| pixels(*rect))
            .collect();
        Ok(patches(bounds, &moved, &drawn))
    }
}

fn fitting<T>(bytes: u32) -> usize {
    (bytes as usize).div_ceil(size_of::<T>())
}

impl Drop for Acquired<'_> {
    fn drop(&mut self) {
        // SAFETY: This value stands for exactly one acquired image.
        let _ = unsafe { self.duplication.ReleaseFrame() };
    }
}

/// One monitor on the graphics card that draws it.
pub(crate) struct Copied {
    gpu: Gpu,
    duplication: IDXGIOutputDuplication,
    canvas: ID3D11Texture2D,
    bounds: PixelRect,
    whole: bool,
}

/// The monitor named `device` and the card it is connected to.
fn find(device: &str) -> Result<(IDXGIAdapter1, IDXGIOutput1), Blocked> {
    // SAFETY: The calls walk the lists of cards and monitors, which end with an error.
    unsafe {
        let factory: IDXGIFactory1 =
            CreateDXGIFactory1().map_err(failed("list the graphics cards"))?;
        for card in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(card) else {
                break;
            };
            for number in 0.. {
                let Ok(output) = adapter.EnumOutputs(number) else {
                    break;
                };
                let named = output.GetDesc().map_err(blocked)?;
                if text(&named.DeviceName) == device {
                    return Ok((adapter, output.cast().map_err(blocked)?));
                }
            }
        }
    }
    Err(Blocked::Unfit("no graphics card shows this monitor"))
}

fn has_high_range(output: &IDXGIOutput1) -> bool {
    output
        .cast::<IDXGIOutput6>()
        // SAFETY: The call only reads the description of the monitor.
        .and_then(|output| unsafe { output.GetDesc1() })
        .is_ok_and(|shown| shown.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
}

impl Copied {
    pub(crate) fn open(device: &str) -> Result<Self, Blocked> {
        let (adapter, output) = find(device)?;
        if has_high_range(&output) {
            return Err(Blocked::Unfit("the monitor shows a high dynamic range"));
        }
        let gpu = Gpu::open(Some(&adapter))?;
        // SAFETY: The device was opened on the card that shows this monitor, and GetDesc only reads.
        let (duplication, shape) = unsafe {
            let duplication = output.DuplicateOutput(&gpu.device).map_err(blocked)?;
            let shape = duplication.GetDesc();
            (duplication, shape)
        };
        if ![DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED].contains(&shape.Rotation)
        {
            return Err(Blocked::Unfit("the monitor is turned"));
        }
        let size = (shape.ModeDesc.Width, shape.ModeDesc.Height);
        Ok(Self {
            canvas: gpu.canvas(size)?,
            gpu,
            duplication,
            bounds: PixelRect {
                x: 0,
                y: 0,
                width: size.0,
                height: size.1,
            },
            whole: false,
        })
    }

    /// Takes over what changed. An unchanged screen costs nothing.
    pub(crate) fn refresh(&mut self) -> Result<(), Blocked> {
        let deadline = Instant::now() + FIRST_IMAGE;
        let mut taken = 0;
        while taken < CATCH_UP {
            let wait = if self.whole { 0 } else { STEP_MS };
            let Some(image) = Acquired::next(&self.duplication, wait).map_err(blocked)? else {
                if self.whole {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(Blocked::Unfit("the monitor delivers no image"));
                }
                continue;
            };
            taken += 1;
            if !image.is_new() {
                continue;
            }
            if image.info.ProtectedContentMaskedOut.as_bool() {
                return Err(Blocked::Unfit("part of the monitor is protected"));
            }
            let mut shape = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: The out-pointer is writable.
            unsafe { image.image.GetDesc(&mut shape) };
            if shape.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err(Blocked::Unfit("the monitor uses an unusual pixel format"));
            }
            if (shape.Width, shape.Height) != (self.bounds.width, self.bounds.height) {
                return Err(Blocked::Lost);
            }
            let changed = if self.whole {
                image.changed(self.bounds).map_err(blocked)?
            } else {
                vec![self.bounds]
            };
            for patch in changed {
                self.gpu.copy(&image.image, &self.canvas, patch);
            }
            self.whole = true;
        }
        if self.whole {
            Ok(())
        } else {
            Err(Blocked::Unfit("the monitor delivers no image"))
        }
    }

    pub(crate) fn read(&self, part: PixelRect) -> Result<Frame, Blocked> {
        let part = crate::patches::overlap(part, self.bounds).filter(|inside| *inside == part);
        let part = part.ok_or(Blocked::Lost)?;
        Ok(self.gpu.read(&self.canvas, part)?)
    }
}
