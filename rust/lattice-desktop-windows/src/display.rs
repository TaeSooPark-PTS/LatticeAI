//! The monitors, measured in real pixels.

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::computer::DisplayInfo;
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::core::BOOL;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::geometry::Monitor;
use crate::win::{pixels, text};

/// While it lives, this thread sees every monitor in its own pixels.
pub(crate) struct PerMonitor(DPI_AWARENESS_CONTEXT);

impl PerMonitor {
    pub(crate) fn enter() -> HarnessResult<Self> {
        [
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
        ]
        .into_iter()
        // SAFETY: The call takes a constant and only changes this thread.
        .map(|context| unsafe { SetThreadDpiAwarenessContext(context) })
        .find(|before| !before.0.is_null())
        .map(Self)
        .ok_or_else(|| HarnessError::unsupported("desktop control before Windows 10 version 1607"))
    }
}

impl Drop for PerMonitor {
    fn drop(&mut self) {
        // SAFETY: The context was returned by the same call on this thread.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

/// Every monitor with its place and scale.
pub fn monitors() -> HarnessResult<Vec<Monitor>> {
    let _aware = PerMonitor::enter()?;
    let mut found: Vec<Monitor> = Vec::new();
    // SAFETY: The callback runs only during this call, and the pointer leads to `found`, which outlives it.
    let complete = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut found as *mut Vec<Monitor> as isize),
        )
    };
    if !complete.as_bool() || found.is_empty() {
        return Err(HarnessError::backend("windows", "no monitor found", true));
    }
    found.sort_by_key(|monitor| monitor.id);
    Ok(found)
}

/// The handle of the monitor that Windows numbers `id`.
pub(crate) fn handle(id: u32) -> HarnessResult<HMONITOR> {
    let mut sought = Sought { id, found: None };
    // SAFETY: The callback runs only during this call, and the pointer leads to `sought`, which outlives it.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(seek),
            LPARAM(&mut sought as *mut Sought as isize),
        )
    };
    sought
        .found
        .ok_or_else(|| HarnessError::backend("windows", "this monitor is gone", true))
}

struct Sought {
    id: u32,
    found: Option<HMONITOR>,
}

unsafe extern "system" fn seek(monitor: HMONITOR, _: HDC, _: *mut RECT, sought: LPARAM) -> BOOL {
    // SAFETY: `handle` passes a pointer to its own record and waits for this callback.
    let sought = unsafe { &mut *(sought.0 as *mut Sought) };
    let number = device_name(monitor).and_then(|(device, _)| display_number(&device));
    if number == Some(sought.id) {
        sought.found = Some(monitor);
    }
    sought.found.is_none().into()
}

pub(crate) fn displays() -> HarnessResult<Vec<DisplayInfo>> {
    Ok(monitors()?.iter().map(Monitor::display).collect())
}

/// The rectangle `SendInput` measures by.
pub(crate) fn virtual_screen() -> HarnessResult<PixelRect> {
    let _aware = PerMonitor::enter()?;
    // SAFETY: The call only reads a number.
    let metric = |index| unsafe { GetSystemMetrics(index) };
    let size = |index| u32::try_from(metric(index)).ok().filter(|size| *size > 0);
    size(SM_CXVIRTUALSCREEN)
        .zip(size(SM_CYVIRTUALSCREEN))
        .map(|(width, height)| PixelRect {
            x: i64::from(metric(SM_XVIRTUALSCREEN)),
            y: i64::from(metric(SM_YVIRTUALSCREEN)),
            width,
            height,
        })
        .ok_or_else(|| HarnessError::backend("windows", "the desktop has no size", true))
}

pub(crate) fn device_name(monitor: HMONITOR) -> Option<(String, RECT)> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` starts with a MONITORINFO, and its size says that the longer form follows.
    let known = unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast()) };
    known
        .as_bool()
        .then(|| (text(&info.szDevice), info.monitorInfo.rcMonitor))
}

/// The number Windows gives a monitor, as in `\\.\DISPLAY2`.
pub(crate) fn display_number(device: &str) -> Option<u32> {
    device
        .rsplit_once("DISPLAY")
        .and_then(|(_, number)| number.parse().ok())
}

unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
    // SAFETY: `monitors` passes a pointer to its own list and waits for this callback.
    let found = unsafe { &mut *(found.0 as *mut Vec<Monitor>) };
    let Some((device, bounds)) = device_name(monitor) else {
        return true.into();
    };
    let (mut dpi, mut unused) = (0u32, 0u32);
    // SAFETY: Both pointers lead to writable numbers.
    let scaled = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused) };
    if let (Ok(()), Some(id)) = (scaled, display_number(&device)) {
        found.push(Monitor {
            id,
            bounds: pixels(bounds),
            dpi,
        });
    }
    true.into()
}
