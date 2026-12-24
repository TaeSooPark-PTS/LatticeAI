//! The desktop of the platform this was built for.

use std::sync::Arc;

use lattice_control_core::port::DesktopPort;
use lattice_harness_api::computer::UiInspector;
use lattice_harness_api::HarnessResult;

use crate::capture::RegionCapturer;

/// What a [`super::Desktop`] is made of on this platform.
pub struct Parts {
    pub inspector: Arc<dyn UiInspector>,
    pub capturer: Arc<RegionCapturer>,
    pub port: Arc<dyn DesktopPort>,
}

#[cfg(target_os = "macos")]
pub fn parts() -> HarnessResult<Parts> {
    use lattice_desktop_macos::{ax, ocr, port, sck};
    let inspector = ax::AxInspector::new();
    let port = Arc::new(port::MacDesktop::new(inspector.cache())?);
    let inspector: Arc<dyn UiInspector> = Arc::new(inspector);
    Ok(Parts {
        capturer: Arc::new(
            RegionCapturer::new(Arc::new(sck::ScreenCaptureKitSource::default()))
                .with_inspector(inspector.clone())
                .with_reader(Arc::new(ocr::VisionReader)),
        ),
        inspector,
        port,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn parts() -> HarnessResult<Parts> {
    use crate::stub;
    let inspector: Arc<dyn UiInspector> = Arc::new(stub::UnsupportedInspector);
    Ok(Parts {
        capturer: Arc::new(
            RegionCapturer::new(Arc::new(stub::UnsupportedFrameSource))
                .with_inspector(inspector.clone()),
        ),
        inspector,
        port: Arc::new(stub::UnsupportedDesktop),
    })
}

/// Runs `work` while the main thread does what the platform keeps it for.
#[cfg(target_os = "macos")]
pub fn with_main_thread(
    work: impl FnOnce() -> HarnessResult<()> + Send + 'static,
) -> HarnessResult<()> {
    lattice_desktop_macos::hud::run_main_loop_during(work)
}

#[cfg(not(target_os = "macos"))]
pub fn with_main_thread(
    work: impl FnOnce() -> HarnessResult<()> + Send + 'static,
) -> HarnessResult<()> {
    work()
}
