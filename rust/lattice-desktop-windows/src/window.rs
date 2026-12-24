//! Which window is in front, and which one lies under a pixel.

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

use crate::display::PerMonitor;
use crate::geometry::Pixel;
use crate::process;
use crate::win::{handle, number, pixels, text};

const FRAME_HOST: &str = "applicationframehost.exe";
const HOSTED_CLASS: &str = "Windows.UI.Core.CoreWindow";

/// A top-level window and the process whose content it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub window: u64,
    pub pid: u32,
}

/// A window on the desktop with its place in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub seen: Seen,
    pub bounds: PixelRect,
    pub click_through: bool,
}

fn owner_pid(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` is writable, and an unknown window leaves it at zero.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

fn class_name(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: The buffer is writable, and the call keeps to its length.
    unsafe { GetClassNameW(window, &mut buffer) };
    text(&buffer)
}

pub(crate) fn title(window: u64) -> String {
    let mut buffer = [0u16; 512];
    // SAFETY: The buffer is writable, and the call keeps to its length.
    unsafe { GetWindowTextW(handle(window), &mut buffer) };
    text(&buffer)
}

struct Hosted {
    host: u32,
    content: Option<u32>,
}

unsafe extern "system" fn find_content(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `content_pid` passes a pointer to its own value and waits for this callback.
    let found = unsafe { &mut *(found.0 as *mut Hosted) };
    let pid = owner_pid(window);
    if pid != found.host && class_name(window) == HOSTED_CLASS {
        found.content = Some(pid);
        return false.into();
    }
    true.into()
}

/// The process behind a window. Windows draws the frame of a store
/// application in a process of its own.
fn content_pid(window: HWND) -> u32 {
    let host = owner_pid(window);
    if process::program_name(host).as_deref() != Some(FRAME_HOST) {
        return host;
    }
    let mut found = Hosted {
        host,
        content: None,
    };
    // SAFETY: The callback runs only during this call, and the pointer leads to `found`, which outlives it.
    let _ = unsafe {
        EnumChildWindows(
            Some(window),
            Some(find_content),
            LPARAM(&mut found as *mut Hosted as isize),
        )
    };
    found.content.unwrap_or(host)
}

fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: The attribute is a 32-bit number, and the size says so.
    let read = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    read.is_ok() && cloaked != 0
}

fn is_shown(window: HWND) -> bool {
    // SAFETY: Both calls only read the state of a window.
    let visible = unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() };
    visible && !is_cloaked(window)
}

fn is_click_through(window: HWND) -> bool {
    // SAFETY: The call only reads the style of a window.
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    let both = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
    style & both == both
}

/// The visible frame, without the shadow that a window rectangle includes.
fn bounds_of(window: HWND) -> Option<PixelRect> {
    let mut rect = RECT::default();
    // SAFETY: The attribute is a rectangle, and the size says so.
    let framed = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if framed.is_err() {
        // SAFETY: `rect` is writable.
        unsafe { GetWindowRect(window, &mut rect) }.ok()?;
    }
    Some(pixels(rect)).filter(|bounds| bounds.width > 0 && bounds.height > 0)
}

unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `placed` passes a pointer to its own list and waits for this callback.
    let found = unsafe { &mut *(found.0 as *mut Vec<HWND>) };
    found.push(window);
    true.into()
}

/// Every window a person can see, from the front to the back, without the
/// ones of this process.
pub(crate) fn placed() -> HarnessResult<Vec<Placed>> {
    let _aware = PerMonitor::enter()?;
    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: The callback runs only during this call, and the pointer leads to `handles`, which outlives it.
    unsafe {
        EnumWindows(
            Some(collect),
            LPARAM(&mut handles as *mut Vec<HWND> as isize),
        )
    }
    .map_err(crate::win::failed("list windows"))?;
    let own = std::process::id();
    Ok(handles
        .into_iter()
        .filter(|window| owner_pid(*window) != own && is_shown(*window))
        .filter_map(|window| {
            Some(Placed {
                bounds: bounds_of(window)?,
                seen: Seen {
                    window: number(window),
                    pid: content_pid(window),
                },
                click_through: is_click_through(window),
            })
        })
        .collect())
}

fn holds(bounds: PixelRect, at: Pixel) -> bool {
    at.x >= bounds.x
        && at.y >= bounds.y
        && at.x < bounds.x + i64::from(bounds.width)
        && at.y < bounds.y + i64::from(bounds.height)
}

/// The window that a click at `at` would reach.
pub(crate) fn topmost_at(windows: &[Placed], at: Pixel) -> HarnessResult<Seen> {
    let _aware = PerMonitor::enter()?;
    let nothing = || HarnessError::not_found(format!("a window at ({}, {})", at.x, at.y));
    let point = POINT {
        x: i32::try_from(at.x).map_err(|_| nothing())?,
        y: i32::try_from(at.y).map_err(|_| nothing())?,
    };
    // SAFETY: Both calls take plain values and only read window state.
    let hit = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
    let mut stacked = windows
        .iter()
        .filter(|window| holds(window.bounds, at) && !window.click_through);
    let first = stacked.next().ok_or_else(nothing)?;
    if owner_pid(hit) == std::process::id() || first.seen.window == number(hit) {
        return Ok(first.seen);
    }
    // SAFETY: The call only reads the state of a window.
    let blocks = unsafe {
        !windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(handle(first.seen.window))
            .as_bool()
    };
    if blocks {
        return Ok(first.seen);
    }
    stacked
        .find(|window| window.seen.window == number(hit))
        .map(|window| window.seen)
        .ok_or_else(nothing)
}

/// The window that would receive the next key.
pub(crate) fn front() -> HarnessResult<Seen> {
    // SAFETY: Both calls take plain values and only read window state.
    let window = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
    if window.is_invalid() {
        return Err(HarnessError::backend(
            "windows",
            "no window is in front",
            true,
        ));
    }
    Ok(Seen {
        window: number(window),
        pid: content_pid(window),
    })
}

/// The frontmost window of an application.
pub(crate) fn of_app(app: &str) -> HarnessResult<Placed> {
    let front = front().ok();
    let own: Vec<Placed> = placed()?
        .into_iter()
        .filter(|window| process::app_id(window.seen.pid) == app)
        .collect();
    own.iter()
        .find(|window| front == Some(window.seen))
        .or_else(|| own.first())
        .copied()
        .ok_or_else(|| HarnessError::not_found(format!("a visible window of {app}")))
}
