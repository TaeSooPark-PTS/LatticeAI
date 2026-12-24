use std::ffi::c_void;

use core_foundation_sys::array::CFArrayRef;
use core_foundation_sys::base::{CFTypeID, CFTypeRef};
use core_foundation_sys::dictionary::CFDictionaryRef;
use core_foundation_sys::mach_port::CFMachPortRef;
use core_foundation_sys::string::CFStringRef;
use objc2::encode::{Encode, Encoding, RefEncode};

pub type AxElementRef = *const c_void;
pub type AxError = i32;
pub type CgEventRef = *mut c_void;
pub type CgEventSourceRef = *mut c_void;
pub type CgImageRef = *mut c_void;
pub type CgContextRef = *mut c_void;
pub type CgColorSpaceRef = *mut c_void;
pub type CgDisplayModeRef = *mut c_void;
pub type CgEventTapProxy = *mut c_void;
pub type CgEventTapCallback =
    extern "C" fn(CgEventTapProxy, u32, CgEventRef, *mut c_void) -> CgEventRef;

pub const AX_SUCCESS: AxError = 0;
pub const AX_VALUE_CGPOINT: u32 = 1;
pub const AX_VALUE_CGSIZE: u32 = 2;

pub const EVENT_LEFT_DOWN: u32 = 1;
pub const EVENT_LEFT_UP: u32 = 2;
pub const EVENT_RIGHT_DOWN: u32 = 3;
pub const EVENT_RIGHT_UP: u32 = 4;
pub const EVENT_MOUSE_MOVED: u32 = 5;
pub const EVENT_LEFT_DRAGGED: u32 = 6;
pub const EVENT_KEY_DOWN: u32 = 10;
pub const EVENT_OTHER_DOWN: u32 = 25;
pub const EVENT_OTHER_UP: u32 = 26;
pub const EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
pub const EVENT_TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
pub const MOUSE_BUTTON_LEFT: u32 = 0;
pub const MOUSE_BUTTON_RIGHT: u32 = 1;
pub const MOUSE_BUTTON_CENTER: u32 = 2;
pub const FIELD_MOUSE_CLICK_STATE: u32 = 1;
pub const FIELD_KEYBOARD_KEYCODE: u32 = 9;
pub const SCROLL_UNIT_LINE: u32 = 1;
pub const HID_EVENT_TAP: u32 = 0;
pub const SESSION_EVENT_TAP: u32 = 1;
pub const HEAD_INSERT: u32 = 0;
pub const TAP_LISTEN_ONLY: u32 = 1;
pub const SOURCE_USER_DATA: u32 = 42;
pub const SYNTHETIC_MARKER: i64 = 0x4c415454494345;
pub const SOURCE_PRIVATE: i32 = -1;
pub const WINDOW_LIST_ON_SCREEN: u32 = 1;
pub const WINDOW_LIST_EXCLUDE_DESKTOP: u32 = 16;
pub const ALPHA_PREMULTIPLIED_LAST: u32 = 1;
pub const BYTE_ORDER_32_BIG: u32 = 4 << 12;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CgPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CgSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CgRect {
    pub origin: CgPoint,
    pub size: CgSize,
}

// SAFETY: `CgPoint` is `#[repr(C)]` with two f64 fields, exactly the CGPoint layout this encoding names.
unsafe impl Encode for CgPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

// SAFETY: A pointer to the `#[repr(C)]` CgPoint has the same encoding as a pointer to CGPoint.
unsafe impl RefEncode for CgPoint {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

// SAFETY: `CgSize` is `#[repr(C)]` with two f64 fields, exactly the CGSize layout this encoding names.
unsafe impl Encode for CgSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

// SAFETY: A pointer to the `#[repr(C)]` CgSize has the same encoding as a pointer to CGSize.
unsafe impl RefEncode for CgSize {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

// SAFETY: `CgRect` is `#[repr(C)]` with a CgPoint then a CgSize, exactly the CGRect layout this encoding names.
unsafe impl Encode for CgRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CgPoint::ENCODING, CgSize::ENCODING]);
}

// SAFETY: A pointer to the `#[repr(C)]` CgRect has the same encoding as a pointer to CGRect.
unsafe impl RefEncode for CgRect {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    pub fn AXIsProcessTrusted() -> u8;
    pub fn AXUIElementCreateSystemWide() -> AxElementRef;
    pub fn AXUIElementCreateApplication(pid: i32) -> AxElementRef;
    pub fn AXUIElementCopyAttributeValue(
        element: AxElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AxError;
    pub fn AXUIElementCopyActionNames(element: AxElementRef, names: *mut CFArrayRef) -> AxError;
    pub fn AXUIElementPerformAction(element: AxElementRef, action: CFStringRef) -> AxError;
    pub fn AXUIElementGetPid(element: AxElementRef, pid: *mut i32) -> AxError;
    pub fn AXUIElementSetMessagingTimeout(element: AxElementRef, seconds: f32) -> AxError;
    pub fn AXValueGetTypeID() -> CFTypeID;
    pub fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub fn CGPreflightScreenCaptureAccess() -> bool;
    pub fn CGMainDisplayID() -> u32;
    pub fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    pub fn CGDisplayBounds(display: u32) -> CgRect;
    pub fn CGDisplayCopyDisplayMode(display: u32) -> CgDisplayModeRef;
    pub fn CGDisplayModeGetPixelWidth(mode: CgDisplayModeRef) -> usize;
    pub fn CGDisplayModeGetPixelHeight(mode: CgDisplayModeRef) -> usize;
    pub fn CGDisplayModeRelease(mode: CgDisplayModeRef);
    pub fn CGWindowListCopyWindowInfo(option: u32, relative: u32) -> CFArrayRef;
    pub fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CgRect)
        -> bool;
    pub fn CGEventSourceCreate(state: i32) -> CgEventSourceRef;
    pub fn CGEventCreateMouseEvent(
        source: CgEventSourceRef,
        kind: u32,
        point: CgPoint,
        button: u32,
    ) -> CgEventRef;
    pub fn CGEventCreateKeyboardEvent(source: CgEventSourceRef, key: u16, down: bool)
        -> CgEventRef;
    pub fn CGEventCreateScrollWheelEvent2(
        source: CgEventSourceRef,
        units: u32,
        count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> CgEventRef;
    pub fn CGEventKeyboardSetUnicodeString(event: CgEventRef, length: usize, text: *const u16);
    pub fn CGEventSetFlags(event: CgEventRef, flags: u64);
    pub fn CGEventGetFlags(event: CgEventRef) -> u64;
    pub fn CGEventSetIntegerValueField(event: CgEventRef, field: u32, value: i64);
    pub fn CGEventGetIntegerValueField(event: CgEventRef, field: u32) -> i64;
    pub fn CGEventPost(tap: u32, event: CgEventRef);
    pub fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        mask: u64,
        callback: CgEventTapCallback,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    pub fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    pub fn CGColorSpaceCreateDeviceRGB() -> CgColorSpaceRef;
    pub fn CGColorSpaceRelease(space: CgColorSpaceRef);
    pub fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CgColorSpaceRef,
        info: u32,
    ) -> CgContextRef;
    pub fn CGContextDrawImage(context: CgContextRef, rect: CgRect, image: CgImageRef);
    pub fn CGContextRelease(context: CgContextRef);
    pub fn CGImageRetain(image: CgImageRef) -> CgImageRef;
    pub fn CGImageRelease(image: CgImageRef);
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    pub fn IsSecureEventInputEnabled() -> u8;
}

#[link(name = "ScreenCaptureKit", kind = "framework")]
unsafe extern "C" {}
