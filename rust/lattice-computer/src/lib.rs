pub mod capture;
pub mod coords;
pub mod input;
pub mod kill_switch;
pub mod permissions;
pub mod png;
pub mod roi_diff;
pub mod stub;

#[cfg(target_os = "macos")]
pub mod ax;
#[cfg(target_os = "macos")]
pub mod cg_input;
#[cfg(target_os = "macos")]
pub mod desktop;
#[cfg(target_os = "macos")]
mod ffi;
#[cfg(target_os = "macos")]
mod hotkey;
#[cfg(target_os = "macos")]
pub mod sck;

use std::path::Path;
use std::sync::Arc;

use lattice_harness_api::computer::{InputInjector, ScreenCapturer, UiInspector};

pub use capture::{CaptureStore, FrameSource, GrabPlan, RegionCapturer};
pub use kill_switch::{register_kill_hotkey, AtomicKillSwitch, HotkeyGuard, DEFAULT_KILL_CHORD};
pub use lattice_harness_api::API_VERSION;
pub use permissions::{tcc_report, TccReport, TccState};

pub struct ComputerUse {
    pub inspector: Arc<dyn UiInspector>,
    pub capturer: Arc<dyn ScreenCapturer>,
    pub injector: Arc<dyn InputInjector>,
    pub kill_switch: AtomicKillSwitch,
}

pub fn platform_with_switch(
    data_dir: impl AsRef<Path>,
    kill_switch: AtomicKillSwitch,
) -> ComputerUse {
    platform_with_capture(data_dir, kill_switch).0
}

pub fn platform(data_dir: impl AsRef<Path>) -> ComputerUse {
    platform_with_switch(data_dir, AtomicKillSwitch::new())
}
#[cfg(target_os = "macos")]
pub fn platform_with_capture(
    data_dir: impl AsRef<Path>,
    kill_switch: AtomicKillSwitch,
) -> (ComputerUse, Arc<RegionCapturer>) {
    let inspector = ax::AxInspector::new();
    let injector =
        cg_input::CgInputInjector::new(inspector.cache()).with_switch(kill_switch.clone());
    let inspector: Arc<dyn UiInspector> = Arc::new(inspector);
    let capturer = RegionCapturer::new(Arc::new(sck::ScreenCaptureKitSource), data_dir)
        .with_inspector(inspector.clone());
    let capturer = Arc::new(capturer);
    (
        ComputerUse {
            inspector,
            capturer: capturer.clone(),
            injector: Arc::new(injector),
            kill_switch,
        },
        capturer,
    )
}

#[cfg(not(target_os = "macos"))]
pub fn platform_with_capture(
    data_dir: impl AsRef<Path>,
    kill_switch: AtomicKillSwitch,
) -> (ComputerUse, Arc<RegionCapturer>) {
    let inspector: Arc<dyn UiInspector> = Arc::new(stub::UnsupportedInspector);
    let capturer = RegionCapturer::new(Arc::new(stub::UnsupportedFrameSource), data_dir)
        .with_inspector(inspector.clone());
    let capturer = Arc::new(capturer);
    (
        ComputerUse {
            inspector,
            capturer: capturer.clone(),
            injector: Arc::new(stub::UnsupportedInjector),
            kill_switch,
        },
        capturer,
    )
}

pub fn window_owner(point: lattice_harness_api::computer::LogicalPoint) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let window = desktop::on_screen_windows()
            .ok()?
            .into_iter()
            .find(|w| w.bounds.contains(point))?;
        let app = desktop::app_identity(window.pid);
        (!capture::sensitive_app(&app.bundle_id) && !capture::sensitive_app(&app.name))
            .then_some(app.bundle_id)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = point;
        None
    }
}
