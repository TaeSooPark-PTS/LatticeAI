use std::ffi::{c_char, c_void};

use core_foundation_sys::array::CFArrayRef;
use core_foundation_sys::base::{CFOptionFlags, CFTypeID, CFTypeRef};
use core_foundation_sys::dictionary::CFDictionaryRef;
use core_foundation_sys::mach_port::CFMachPortRef;
use core_foundation_sys::runloop::CFRunLoopRef;
use core_foundation_sys::string::CFStringRef;
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::runtime::AnyObject;

pub type CgReconfigurationCallback = extern "C" fn(u32, u32, *mut c_void);
pub type AxElementRef = *const c_void;
pub type AxError = i32;
pub type CgEventRef = *mut c_void;
pub type CgEventSourceRef = *mut c_void;
pub type CgImageRef = *mut CgImage;
pub type CgContextRef = *mut CgContext;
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
pub const SOURCE_UNIX_PID: u32 = 41;
pub const SOURCE_PRIVATE: i32 = -1;
pub const STATE_SESSION: i32 = 0;
pub const STATE_HARDWARE: i32 = 1;
pub const EVENT_SCROLL: u32 = 22;
pub const WINDOW_LEVEL_DRAGGING: i64 = 500;
pub const PIXEL_BGRA: u32 = 0x4247_5241;
pub const LOCK_READ_ONLY: u64 = 1;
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

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CmTime {
    pub value: i64,
    pub timescale: i32,
    pub flags: u32,
    pub epoch: i64,
}

#[repr(C)]
pub struct CgColor {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct CgImage {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct CgContext {
    _opaque: [u8; 0],
}

// SAFETY: `CmTime` is `#[repr(C)]` with the four fields of CMTime in order, whose struct has no tag name.
unsafe impl Encode for CmTime {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

// SAFETY: `CgImage` is only used behind a pointer, and CGImageRef is a pointer to `struct CGImage`.
unsafe impl RefEncode for CgImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

// SAFETY: `CgContext` is only used behind a pointer, and CGContextRef is a pointer to `struct CGContext`.
unsafe impl RefEncode for CgContext {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGContext", &[]));
}

// SAFETY: `CgColor` is only used behind a pointer, and CGColorRef is a pointer to `struct CGColor`.
unsafe impl RefEncode for CgColor {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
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
    pub fn AXUIElementIsAttributeSettable(
        element: AxElementRef,
        attribute: CFStringRef,
        settable: *mut u8,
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
    pub fn CGDisplayRegisterReconfigurationCallback(
        callback: CgReconfigurationCallback,
        info: *mut c_void,
    ) -> i32;
    pub fn CGDisplayRemoveReconfigurationCallback(
        callback: CgReconfigurationCallback,
        info: *mut c_void,
    ) -> i32;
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
    pub fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    pub fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    pub fn CGColorCreateGenericRGB(red: f64, green: f64, blue: f64, alpha: f64) -> *mut CgColor;
    pub fn CGColorRelease(color: *mut CgColor);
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
    pub fn CGBitmapContextCreateImage(context: CgContextRef) -> CgImageRef;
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

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    pub fn CMSampleBufferGetImageBuffer(sample: *mut c_void) -> *mut c_void;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    pub fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    pub fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    pub fn CVPixelBufferGetBaseAddress(buffer: *mut c_void) -> *mut c_void;
    pub fn CVPixelBufferGetBytesPerRow(buffer: *mut c_void) -> usize;
    pub fn CVPixelBufferGetWidth(buffer: *mut c_void) -> usize;
    pub fn CVPixelBufferGetHeight(buffer: *mut c_void) -> usize;
    pub fn CVPixelBufferGetPixelFormatType(buffer: *mut c_void) -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRunLoopPerformBlock(run_loop: CFRunLoopRef, mode: CFTypeRef, block: *const c_void);
    pub fn CFLocaleCopyPreferredLanguages() -> CFArrayRef;
    pub fn CFUserNotificationDisplayAlert(
        timeout: f64,
        flags: CFOptionFlags,
        icon: CFTypeRef,
        sound: CFTypeRef,
        localization: CFTypeRef,
        header: CFStringRef,
        message: CFStringRef,
        default_button: CFStringRef,
        alternate_button: CFStringRef,
        other_button: CFStringRef,
        response: *mut CFOptionFlags,
    ) -> i32;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    pub fn SecCodeCopyGuestWithAttributes(
        host: *mut c_void,
        attributes: CFDictionaryRef,
        flags: u32,
        guest: *mut *mut c_void,
    ) -> i32;
    pub fn SecCodeCheckValidity(code: *mut c_void, flags: u32, requirement: *mut c_void) -> i32;
    pub fn SecCodeCopySigningInformation(
        code: *mut c_void,
        flags: u32,
        information: *mut CFDictionaryRef,
    ) -> i32;
}

unsafe extern "C" {
    pub fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> i32;
    pub fn sandbox_free_error(error: *mut c_char);
    pub fn dispatch_queue_create(
        label: *const c_char,
        attributes: *mut AnyObject,
    ) -> *mut AnyObject;
}
