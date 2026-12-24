//! Hearing that the displays or the visible space change.

use std::ffi::c_void;
use std::ptr;

use block2::RcBlock;
use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use lattice_control_core::layout::LayoutSignal;
use lattice_harness_api::{HarnessError, HarnessResult};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;

use crate::ffi;
use crate::sck::{class, Sendable};

extern "C" fn displays_change(_display: u32, _flags: u32, info: *mut c_void) {
    // SAFETY: `info` is the leaked LayoutSignal that `watch` registered, so it is never null and never freed.
    let signal = unsafe { &*(info as *const LayoutSignal) };
    signal.invalidate();
}

/// Ends arrangements until it is dropped.
pub struct ArrangementWatch {
    signal: &'static LayoutSignal,
    center: Sendable<Retained<AnyObject>>,
    observer: Sendable<Retained<AnyObject>>,
}

// SAFETY: a shared reference to the watch offers nothing, and its objects are only used again by the one owner that drops it.
unsafe impl Sync for ArrangementWatch {}

fn info_of(signal: &'static LayoutSignal) -> *mut c_void {
    ptr::from_ref(signal).cast_mut().cast()
}

/// Calls [`LayoutSignal::invalidate`] at the start and at the end of every
/// change of the displays and whenever another space becomes visible.
pub fn watch(signal: LayoutSignal) -> HarnessResult<ArrangementWatch> {
    let space_signal = signal.clone();
    // WHY: the system may still be inside the callback when it is removed, so its data stays for good.
    let signal: &'static LayoutSignal = Box::leak(Box::new(signal));
    let workspace = class(c"NSWorkspace")?;
    let name = CFString::from_static_string("NSWorkspaceActiveSpaceDidChangeNotification");
    let block = RcBlock::new(move |_notice: *mut AnyObject| space_signal.invalidate());
    // SAFETY: NSWorkspace answers these messages on any thread, a CFString is an NSString, null means every object and the posting thread, and the center copies the block, which only holds an atomic counter.
    let (center, observer) = unsafe {
        let shared: Retained<AnyObject> = msg_send![workspace, sharedWorkspace];
        let center: Retained<AnyObject> = msg_send![&*shared, notificationCenter];
        let observer: Retained<AnyObject> = msg_send![
            &*center,
            addObserverForName: name.as_concrete_TypeRef().cast::<AnyObject>(),
            object: ptr::null::<AnyObject>(),
            queue: ptr::null::<AnyObject>(),
            usingBlock: &*block
        ];
        (center, observer)
    };
    let watch = ArrangementWatch {
        signal,
        center: Sendable(center),
        observer: Sendable(observer),
    };
    // SAFETY: the callback has the declared signature and its data is never freed.
    let status =
        unsafe { ffi::CGDisplayRegisterReconfigurationCallback(displays_change, info_of(signal)) };
    if status != 0 {
        return Err(HarnessError::backend(
            "coregraphics",
            format!("CGDisplayRegisterReconfigurationCallback failed with {status}"),
            true,
        ));
    }
    Ok(watch)
}

impl Drop for ArrangementWatch {
    fn drop(&mut self) {
        // SAFETY: the pair of callback and data is the registered one, and the observer came from this center and is still retained.
        unsafe {
            ffi::CGDisplayRemoveReconfigurationCallback(displays_change, info_of(self.signal));
            let _: () = msg_send![&*self.center.0, removeObserver: &*self.observer.0];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::layout::LayoutTracker;

    #[test]
    fn a_change_of_the_displays_ends_the_epoch() {
        let tracker = LayoutTracker::default();
        let signal = tracker.signal();
        let watch = watch(signal.clone()).expect("watch");
        let before = signal.epoch();
        displays_change(1, 0, info_of(watch.signal));
        assert_ne!(signal.epoch(), before);
    }

    #[test]
    fn another_space_ends_the_epoch_until_the_watch_ends() {
        let signal = LayoutTracker::default().signal();
        let watch = watch(signal.clone()).expect("watch");
        let name = CFString::from_static_string("NSWorkspaceActiveSpaceDidChangeNotification");
        let center = watch.center.0.clone();
        let post = || {
            // SAFETY: the center is live and the name is a live string; a notification without an object is allowed.
            unsafe {
                let _: () = msg_send![
                    &*center,
                    postNotificationName: name.as_concrete_TypeRef().cast::<AnyObject>(),
                    object: ptr::null::<AnyObject>()
                ];
            }
        };
        let before = signal.epoch();
        post();
        let after = signal.epoch();
        assert_ne!(after, before);
        drop(watch);
        post();
        assert_eq!(signal.epoch(), after);
    }
}
