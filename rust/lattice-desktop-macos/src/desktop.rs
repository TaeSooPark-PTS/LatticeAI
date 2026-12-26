use std::collections::HashMap;
use std::ffi::CStr;
use std::path::Path;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::bundle::CFBundle;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation::url::CFURL;
use core_foundation_sys::dictionary::CFDictionaryRef;
use lattice_harness_api::computer::{DisplayInfo, LogicalPoint, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::ffi;

const MAX_DISPLAYS: usize = 16;

pub fn rect(rect: ffi::CgRect) -> LogicalRect {
    LogicalRect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

pub fn display_info(display_id: u32) -> DisplayInfo {
    // SAFETY: `CGDisplayBounds` takes a plain display id and returns a value type; unknown ids yield an empty rect.
    let bounds = rect(unsafe { ffi::CGDisplayBounds(display_id) });
    // SAFETY: `CGDisplayCopyDisplayMode` takes a plain display id and returns a +1 mode or null, checked next.
    let mode = unsafe { ffi::CGDisplayCopyDisplayMode(display_id) };
    let (pixel_width, pixel_height) = if mode.is_null() {
        (bounds.width as usize, bounds.height as usize)
    } else {
        // SAFETY: `mode` is non-null and owned until the release below.
        let size = unsafe {
            (
                ffi::CGDisplayModeGetPixelWidth(mode),
                ffi::CGDisplayModeGetPixelHeight(mode),
            )
        };
        // SAFETY: `mode` is non-null, came from a Copy function, and is released exactly once after its last use.
        unsafe { ffi::CGDisplayModeRelease(mode) };
        size
    };
    let scale_factor = if bounds.width > 0.0 {
        pixel_width as f64 / bounds.width
    } else {
        1.0
    };
    DisplayInfo {
        display_id,
        scale_factor,
        logical: bounds,
        pixel_width: pixel_width as u32,
        pixel_height: pixel_height as u32,
    }
}

pub fn displays() -> HarnessResult<Vec<DisplayInfo>> {
    let mut ids = [0u32; MAX_DISPLAYS];
    let mut count = 0u32;
    // SAFETY: `ids` has MAX_DISPLAYS writable slots, that capacity is passed, and `count` is a writable local.
    let status =
        unsafe { ffi::CGGetActiveDisplayList(MAX_DISPLAYS as u32, ids.as_mut_ptr(), &mut count) };
    if status != 0 {
        return Err(HarnessError::backend(
            "coregraphics",
            format!("CGGetActiveDisplayList failed with {status}"),
            true,
        ));
    }
    // SAFETY: `CGMainDisplayID` takes no arguments and returns a plain id.
    let main = unsafe { ffi::CGMainDisplayID() };
    let mut list: Vec<DisplayInfo> = ids[..count as usize]
        .iter()
        .map(|id| display_info(*id))
        .collect();
    list.sort_by_key(|display| display.display_id != main);
    if list.is_empty() {
        return Err(HarnessError::not_found("an active display"));
    }
    Ok(list)
}

pub fn bundle_path_for_pid(pid: i32) -> Option<String> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buffer` owns PROC_PIDPATHINFO_MAXSIZE writable bytes and that exact length is passed.
    let written =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if written <= 0 {
        return None;
    }
    let executable = CStr::from_bytes_until_nul(&buffer)
        .ok()?
        .to_string_lossy()
        .into_owned();
    let end = executable.find(".app/")?;
    Some(executable[..end + 4].to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIdentity {
    pub bundle_id: String,
    pub name: String,
}

pub fn app_identity(pid: i32) -> AppIdentity {
    let fallback = AppIdentity {
        bundle_id: format!("pid:{pid}"),
        name: format!("pid {pid}"),
    };
    let Some(path) = bundle_path_for_pid(pid) else {
        return fallback;
    };
    let name = Path::new(&path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.name.clone());
    let bundle_id = CFURL::from_path(&path, true)
        .and_then(CFBundle::new)
        .and_then(|bundle| {
            // SAFETY: `bundle` is a live CFBundle for the duration of the call; the identifier is borrowed under the get rule.
            let identifier = unsafe {
                core_foundation_sys::bundle::CFBundleGetIdentifier(bundle.as_concrete_TypeRef())
            };
            (!identifier.is_null())
                // SAFETY: `identifier` is non-null and owned by the live bundle, so the get rule retains it before the bundle can drop.
                .then(|| unsafe { CFString::wrap_under_get_rule(identifier) }.to_string())
        })
        .unwrap_or(fallback.bundle_id);
    AppIdentity { bundle_id, name }
}

/// The version its maker gave the application behind `pid`.
pub fn app_version(pid: i32) -> Option<String> {
    let bundle = CFURL::from_path(bundle_path_for_pid(pid)?, true).and_then(CFBundle::new)?;
    let key = CFString::from_static_string("CFBundleShortVersionString");
    bundle
        .info_dictionary()
        .find(&key)
        .and_then(|value| value.downcast::<CFString>())
        .map(|version| version.to_string())
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub id: u64,
    pub pid: i32,
    pub layer: i64,
    pub bounds: LogicalRect,
}

fn number(dict: &CFDictionary<CFString, CFType>, key: &'static str) -> Option<i64> {
    dict.find(CFString::from_static_string(key))
        .and_then(|value| value.downcast::<CFNumber>())
        .and_then(|value| value.to_i64())
}

pub fn on_screen_windows() -> HarnessResult<Vec<WindowInfo>> {
    // SAFETY: The option flags are plain values; the call returns a +1 array or null, checked next.
    let raw = unsafe {
        ffi::CGWindowListCopyWindowInfo(
            ffi::WINDOW_LIST_ON_SCREEN | ffi::WINDOW_LIST_EXCLUDE_DESKTOP,
            0,
        )
    };
    if raw.is_null() {
        return Err(HarnessError::backend(
            "coregraphics",
            "CGWindowListCopyWindowInfo returned nothing",
            true,
        ));
    }
    // SAFETY: `raw` is non-null and owned at +1 from a Copy function, so the create rule takes that reference.
    let array: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(raw) };
    let mut windows = Vec::new();
    for item in array.iter() {
        let Some(dict) = item.downcast::<CFDictionary>() else {
            continue;
        };
        // SAFETY: `dict` is a live CFDictionary from the retained array, so the get rule adds its own reference.
        let dict: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_get_rule(dict.as_concrete_TypeRef()) };
        let (Some(id), Some(pid), Some(layer)) = (
            number(&dict, "kCGWindowNumber"),
            number(&dict, "kCGWindowOwnerPID"),
            number(&dict, "kCGWindowLayer"),
        ) else {
            continue;
        };
        let Some(bounds) = dict
            .find(CFString::from_static_string("kCGWindowBounds"))
            .map(|value| value.as_CFTypeRef() as CFDictionaryRef)
        else {
            continue;
        };
        let mut frame = ffi::CgRect::default();
        // SAFETY: `bounds` is a dictionary borrowed from the live window entry and `frame` is a writable CgRect.
        if !unsafe { ffi::CGRectMakeWithDictionaryRepresentation(bounds, &mut frame) } {
            continue;
        }
        windows.push(WindowInfo {
            id: id as u64,
            pid: pid as i32,
            layer,
            bounds: rect(frame),
        });
    }
    Ok(windows)
}

pub fn pid_for_bundle(bundle_id: &str) -> HarnessResult<i32> {
    let mut seen: HashMap<i32, bool> = HashMap::new();
    for window in on_screen_windows()? {
        let matches = *seen
            .entry(window.pid)
            .or_insert_with(|| app_identity(window.pid).bundle_id == bundle_id);
        if matches {
            return Ok(window.pid);
        }
    }
    Err(HarnessError::not_found(format!(
        "an on-screen application with bundle id {bundle_id}"
    )))
}

/// The window that a press at `point` reaches. Windows of this process let
/// presses through.
pub fn topmost_at(windows: &[WindowInfo], point: LogicalPoint) -> HarnessResult<&WindowInfo> {
    let own = i32::try_from(std::process::id()).unwrap_or_default();
    windows
        .iter()
        .find(|window| window.pid != own && window.bounds.contains(point))
        .ok_or_else(|| HarnessError::not_found("a window at the target"))
}

/// The topmost ordinary window.
pub fn frontmost_window() -> HarnessResult<WindowInfo> {
    on_screen_windows()?
        .into_iter()
        .find(|window| window.layer == 0 && window.bounds.width > 0.0)
        .ok_or_else(|| HarnessError::not_found("a frontmost application window"))
}

pub fn frontmost_pid() -> HarnessResult<i32> {
    frontmost_window().map(|window| window.pid)
}

pub fn app_window_region(bundle_id: &str) -> HarnessResult<LogicalRect> {
    let pid = pid_for_bundle(bundle_id)?;
    on_screen_windows()?
        .into_iter()
        .find(|window| window.pid == pid && window.layer == 0 && window.bounds.width > 0.0)
        .map(|window| window.bounds)
        .ok_or_else(|| HarnessError::not_found(format!("a visible window of {bundle_id}")))
}
