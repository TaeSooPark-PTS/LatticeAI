//! The desktop of the platform this was built for.

use std::sync::Arc;

use lattice_control_core::port::DesktopPort;
use lattice_harness_api::computer::UiInspector;
use lattice_harness_api::HarnessResult;

use super::session::Permissions;
use crate::capture::RegionCapturer;

/// What a [`super::Desktop`] is made of on this platform.
pub struct Parts {
    pub inspector: Arc<dyn UiInspector>,
    pub capturer: Arc<RegionCapturer>,
    pub port: Arc<dyn DesktopPort>,
    pub permissions: Permissions,
    /// What the input guard has to know about this desktop.
    pub guard_arguments: &'static [&'static str],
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
        permissions: Arc::new(crate::tcc_report),
        guard_arguments: &[],
    })
}

#[cfg(windows)]
pub fn parts() -> HarnessResult<Parts> {
    use lattice_desktop_windows::{capture, port, uia};
    let inspector = uia::UiaInspector::new()?;
    let port = Arc::new(port::WindowsDesktop::new(inspector.cache())?);
    let inspector: Arc<dyn UiInspector> = Arc::new(inspector);
    Ok(Parts {
        capturer: Arc::new(
            RegionCapturer::new(Arc::new(capture::ScreenCapture::new()?))
                .with_inspector(inspector.clone()),
        ),
        inspector,
        port,
        permissions: Arc::new(crate::tcc_report),
        guard_arguments: &[],
    })
}

#[cfg(target_os = "linux")]
pub fn parts() -> HarnessResult<Parts> {
    use lattice_desktop_linux::report::Session;
    use lattice_desktop_linux::wayland::on_demand::OnDemand;
    use lattice_desktop_linux::x11;
    let report = lattice_desktop_linux::probe::LinuxDesktopProbe::from_env().run();
    if let Some(caps) = report.wayland {
        let desk = OnDemand::new(caps, report.permissions(), sharing_choice())?;
        let inspector: Arc<dyn UiInspector> = Arc::new(desk.clone());
        let asked = desk.clone();
        return Ok(Parts {
            capturer: Arc::new(
                RegionCapturer::new(Arc::new(desk.clone())).with_inspector(inspector.clone()),
            ),
            inspector,
            port: Arc::new(desk),
            permissions: Arc::new(move || asked.permissions()),
            guard_arguments: if caps.holding {
                &[super::guard::LETS_GO]
            } else {
                &[]
            },
        });
    }
    if !matches!(report.session, Session::X11 { .. }) {
        return absent();
    }
    let inspector = x11::port::inspector()?;
    let port = Arc::new(x11::port::X11Desktop::new(inspector.cache())?);
    let inspector: Arc<dyn UiInspector> = Arc::new(inspector);
    Ok(Parts {
        capturer: Arc::new(
            RegionCapturer::new(Arc::new(x11::capture::ScreenCapture::new()?))
                .with_inspector(inspector.clone()),
        ),
        inspector,
        port,
        permissions: Arc::new(x11::port::permissions),
        guard_arguments: &[],
    })
}

/// Where the desktop's permission to share the same window again is kept.
#[cfg(target_os = "linux")]
fn sharing_choice() -> Arc<dyn lattice_desktop_linux::wayland::tokens::TokenStore> {
    use lattice_desktop_linux::wayland::tokens::{InFile, InMemory};
    let folder = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".local/state"))
        })
        .map(|state| state.join("lattice-ai"));
    match folder {
        Some(folder) if std::fs::create_dir_all(&folder).is_ok() => {
            Arc::new(InFile::new(folder.join("window-share")))
        }
        _ => Arc::new(InMemory::default()),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn absent() -> HarnessResult<Parts> {
    use crate::stub;
    let inspector: Arc<dyn UiInspector> = Arc::new(stub::UnsupportedInspector);
    Ok(Parts {
        capturer: Arc::new(
            RegionCapturer::new(Arc::new(stub::UnsupportedFrameSource))
                .with_inspector(inspector.clone()),
        ),
        inspector,
        port: Arc::new(stub::UnsupportedDesktop),
        permissions: Arc::new(crate::tcc_report),
        guard_arguments: &[],
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn parts() -> HarnessResult<Parts> {
    absent()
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
