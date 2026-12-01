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
use lattice_harness_api::computer::{DisplayInfo, LogicalRect};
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
    let bounds = rect(unsafe { ffi::CGDisplayBounds(display_id) });
    let mode = unsafe { ffi::CGDisplayCopyDisplayMode(display_id) };
    let (pixel_width, pixel_height) = if mode.is_null() {
        (bounds.width as usize, bounds.height as usize)
    } else {
        let size = unsafe {
            (
                ffi::CGDisplayModeGetPixelWidth(mode),
                ffi::CGDisplayModeGetPixelHeight(mode),
            )
        };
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
    let status =
        unsafe { ffi::CGGetActiveDisplayList(MAX_DISPLAYS as u32, ids.as_mut_ptr(), &mut count) };
    if status != 0 {
        return Err(HarnessError::backend(
            "coregraphics",
            format!("CGGetActiveDisplayList failed with {status}"),
            true,
        ));
    }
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
            let identifier = unsafe {
                core_foundation_sys::bundle::CFBundleGetIdentifier(bundle.as_concrete_TypeRef())
            };
            (!identifier.is_null())
                .then(|| unsafe { CFString::wrap_under_get_rule(identifier) }.to_string())
        })
        .unwrap_or(fallback.bundle_id);
    AppIdentity { bundle_id, name }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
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
    let array: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(raw) };
    let mut windows = Vec::new();
    for item in array.iter() {
        let Some(dict) = item.downcast::<CFDictionary>() else {
            continue;
        };
        let dict: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_get_rule(dict.as_concrete_TypeRef()) };
        let (Some(pid), Some(layer)) = (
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
        if !unsafe { ffi::CGRectMakeWithDictionaryRepresentation(bounds, &mut frame) } {
            continue;
        }
        windows.push(WindowInfo {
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

pub fn frontmost_pid() -> HarnessResult<i32> {
    on_screen_windows()?
        .into_iter()
        .find(|window| window.layer == 0 && window.bounds.width > 0.0)
        .map(|window| window.pid)
        .ok_or_else(|| HarnessError::not_found("a frontmost application window"))
}

pub fn app_window_region(bundle_id: &str) -> HarnessResult<LogicalRect> {
    let pid = pid_for_bundle(bundle_id)?;
    on_screen_windows()?
        .into_iter()
        .find(|window| window.pid == pid && window.layer == 0 && window.bounds.width > 0.0)
        .map(|window| window.bounds)
        .ok_or_else(|| HarnessError::not_found(format!("a visible window of {bundle_id}")))
}
