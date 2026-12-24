//! The pointer that shows where the assistant is about to act.
//!
//! It is a window that lets every press through and that no screen capture,
//! ours included, can see.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use block2::RcBlock;
use core_foundation::base::TCFType;
use core_foundation::runloop::{
    kCFRunLoopCommonModes, kCFRunLoopDefaultMode, CFRunLoop, CFRunLoopRunResult,
};
use lattice_control_core::port::PointerCue;
use lattice_harness_api::computer::LogicalPoint;
use lattice_harness_api::{HarnessError, HarnessResult};
use objc2::msg_send;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};

use crate::{desktop, ffi};

const SIZE: f64 = 30.0;
const RING: f64 = 3.0;
const BORDERLESS_NONACTIVATING: usize = 1 << 7;
const BUFFERED: usize = 2;
const STATUS_LEVEL: isize = 25;
const SHARING_NONE: usize = 0;
const EVERY_SPACE: usize = 1 | 1 << 4 | 1 << 6 | 1 << 8;
const ACCESSORY: isize = 1;
const LONG_TURN: Duration = Duration::from_secs(3600);
const NOTHING_TO_RUN: Duration = Duration::from_millis(5);

static RUNNING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static PANEL: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

fn on_main(work: impl Fn() + 'static) {
    let block = RcBlock::new(move || autoreleasepool(|_| work()));
    let main = CFRunLoop::get_main();
    // SAFETY: `main` is the live main run loop, the mode is a constant string, and the callee copies the block, which holds only values that may move to the main thread.
    unsafe {
        ffi::CFRunLoopPerformBlock(
            main.as_concrete_TypeRef(),
            kCFRunLoopCommonModes.cast(),
            RcBlock::as_ptr(&block).cast(),
        );
        core_foundation_sys::runloop::CFRunLoopWakeUp(main.as_concrete_TypeRef());
    }
}

/// Places a square around `at` in the bottom-up coordinates of AppKit.
fn frame_around(at: LogicalPoint, primary_height: f64) -> ffi::CgRect {
    ffi::CgRect {
        origin: ffi::CgPoint {
            x: at.x - SIZE / 2.0,
            y: primary_height - at.y - SIZE / 2.0,
        },
        size: ffi::CgSize {
            width: SIZE,
            height: SIZE,
        },
    }
}

fn paint(layer: *mut AnyObject) {
    if layer.is_null() {
        return;
    }
    // SAFETY: `layer` is a live CALayer, which retains the colours it is given, and each colour is released once after use.
    unsafe {
        let ring = ffi::CGColorCreateGenericRGB(0.16, 0.47, 1.0, 0.95);
        let inside = ffi::CGColorCreateGenericRGB(0.16, 0.47, 1.0, 0.22);
        let _: () = msg_send![layer, setCornerRadius: SIZE / 2.0];
        let _: () = msg_send![layer, setBorderWidth: RING];
        let _: () = msg_send![layer, setBorderColor: ring];
        let _: () = msg_send![layer, setBackgroundColor: inside];
        ffi::CGColorRelease(ring);
        ffi::CGColorRelease(inside);
    }
}

/// Builds the window. Only the main thread calls this.
fn build(frame: ffi::CgRect) -> Option<Retained<AnyObject>> {
    let panel_class = AnyClass::get(c"NSPanel")?;
    let color_class = AnyClass::get(c"NSColor")?;
    // SAFETY: `panel_class` is NSPanel and `alloc` returns an uninitialised instance that is initialised just below.
    let allocated: Allocated<AnyObject> = unsafe { msg_send![panel_class, alloc] };
    // SAFETY: this runs on the main thread, every argument has the type the initialiser and setters expect, and the panel stays retained by its owner.
    unsafe {
        let panel: Option<Retained<AnyObject>> = msg_send![
            allocated,
            initWithContentRect: frame,
            styleMask: BORDERLESS_NONACTIVATING,
            backing: BUFFERED,
            defer: false
        ];
        let panel = panel?;
        let clear: Retained<AnyObject> = msg_send![color_class, clearColor];
        let _: () = msg_send![&*panel, setReleasedWhenClosed: false];
        let _: () = msg_send![&*panel, setOpaque: false];
        let _: () = msg_send![&*panel, setHasShadow: false];
        let _: () = msg_send![&*panel, setBackgroundColor: &*clear];
        let _: () = msg_send![&*panel, setIgnoresMouseEvents: true];
        let _: () = msg_send![&*panel, setHidesOnDeactivate: false];
        let _: () = msg_send![&*panel, setLevel: STATUS_LEVEL];
        let _: () = msg_send![&*panel, setSharingType: SHARING_NONE];
        let _: () = msg_send![&*panel, setCollectionBehavior: EVERY_SPACE];
        let view: *mut AnyObject = msg_send![&*panel, contentView];
        if !view.is_null() {
            let _: () = msg_send![view, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![view, layer];
            paint(layer);
        }
        Some(panel)
    }
}

fn show(at: LogicalPoint) {
    let Some(primary) = desktop::displays().ok().and_then(|all| {
        all.into_iter()
            .find(|display| display.logical.x == 0.0 && display.logical.y == 0.0)
    }) else {
        return;
    };
    let frame = frame_around(at, primary.logical.height);
    PANEL.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = build(frame);
        }
        if let Some(panel) = slot {
            // SAFETY: `panel` is a live NSPanel used on the main thread.
            unsafe {
                let _: () = msg_send![&**panel, setFrame: frame, display: true];
                let _: () = msg_send![&**panel, orderFrontRegardless];
            }
        }
    });
}

fn hide() {
    PANEL.with_borrow(|slot| {
        if let Some(panel) = slot {
            let sender: *mut AnyObject = std::ptr::null_mut();
            // SAFETY: `panel` is a live NSPanel used on the main thread, and a nil sender is allowed.
            unsafe {
                let _: () = msg_send![&**panel, orderOut: sender];
            }
        }
    });
}

/// Moves or hides the pointer. Without a main loop there is nothing to draw on.
pub fn cue(cue: PointerCue) {
    if RUNNING.load(Ordering::SeqCst) {
        on_main(move || match cue {
            PointerCue::Show(at) => show(at),
            PointerCue::Hide => hide(),
        });
    }
}

fn become_accessory() {
    if let Some(application) = AnyClass::get(c"NSApplication") {
        // SAFETY: this runs on the main thread before any window exists; an accessory application has no Dock icon and never takes the focus.
        unsafe {
            let shared: *mut AnyObject = msg_send![application, sharedApplication];
            let _: bool = msg_send![shared, setActivationPolicy: ACCESSORY];
            let _: () = msg_send![shared, finishLaunching];
        }
    }
}

/// Runs `work` on a thread of its own while the main thread draws.
pub fn run_main_loop_during(
    work: impl FnOnce() -> HarnessResult<()> + Send + 'static,
) -> HarnessResult<()> {
    autoreleasepool(|_| become_accessory());
    RUNNING.store(true, Ordering::SeqCst);
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    let worker = thread::Builder::new()
        .name("lattice-control".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            finished.store(true, Ordering::SeqCst);
            on_main(|| CFRunLoop::get_main().stop());
            result
        })
        .map_err(|error| HarnessError::internal(format!("control thread: {error}")))?;
    while !done.load(Ordering::SeqCst) {
        // SAFETY: the default mode is a constant string that lives as long as the program.
        let mode = unsafe { kCFRunLoopDefaultMode };
        let turn = CFRunLoop::run_in_mode(mode, LONG_TURN, false);
        if turn == CFRunLoopRunResult::Finished {
            thread::sleep(NOTHING_TO_RUN);
        }
    }
    RUNNING.store(false, Ordering::SeqCst);
    match worker.join() {
        Ok(Ok(result)) => result,
        Ok(Err(_)) | Err(_) => Err(HarnessError::internal("the control thread panicked")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_centred_on_the_point_in_bottom_up_coordinates() {
        let frame = frame_around(LogicalPoint { x: 100.0, y: 200.0 }, 900.0);
        assert_eq!(frame.origin, ffi::CgPoint { x: 85.0, y: 685.0 });
        assert_eq!(frame.size.width, SIZE);
    }
}
