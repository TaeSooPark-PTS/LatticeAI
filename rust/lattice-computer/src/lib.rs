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

#[cfg(target_os = "macos")]
pub fn platform(data_dir: impl AsRef<Path>) -> ComputerUse {
    let inspector = ax::AxInspector::new();
    let injector = cg_input::CgInputInjector::new(inspector.cache());
    let inspector: Arc<dyn UiInspector> = Arc::new(inspector);
    let capturer = RegionCapturer::new(Arc::new(sck::ScreenCaptureKitSource), data_dir)
        .with_inspector(inspector.clone());
    ComputerUse {
        inspector,
        capturer: Arc::new(capturer),
        injector: Arc::new(injector),
        kill_switch: AtomicKillSwitch::new(),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn platform(data_dir: impl AsRef<Path>) -> ComputerUse {
    let inspector: Arc<dyn UiInspector> = Arc::new(stub::UnsupportedInspector);
    let capturer = RegionCapturer::new(Arc::new(stub::UnsupportedFrameSource), data_dir)
        .with_inspector(inspector.clone());
    ComputerUse {
        inspector,
        capturer: Arc::new(capturer),
        injector: Arc::new(stub::UnsupportedInjector),
        kill_switch: AtomicKillSwitch::new(),
    }
}
