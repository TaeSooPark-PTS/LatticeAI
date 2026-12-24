use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use core_foundation_sys::base::{kCFAllocatorDefault, CFRelease};
use core_foundation_sys::mach_port::{CFMachPortCreateRunLoopSource, CFMachPortInvalidate};
use core_foundation_sys::runloop::{
    kCFRunLoopCommonModes, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRef, CFRunLoopRun,
    CFRunLoopStop,
};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::ffi;
use lattice_control_core::chord::KeyChord;
use lattice_control_core::AtomicKillSwitch;

const START_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_POLL: Duration = Duration::from_millis(10);
const STOP_ATTEMPTS: u32 = 200;

struct TapContext {
    switch: AtomicKillSwitch,
    chord: KeyChord,
    port: AtomicPtr<c_void>,
}

#[derive(Debug)]
struct LoopHandle(CFRunLoopRef);

// SAFETY: CFRunLoopRef is only used from other threads to call CFRunLoopStop, which Apple documents as thread-safe.
unsafe impl Send for LoopHandle {}

extern "C" fn on_event(
    _proxy: ffi::CgEventTapProxy,
    kind: u32,
    event: ffi::CgEventRef,
    info: *mut c_void,
) -> ffi::CgEventRef {
    if info.is_null() {
        return event;
    }
    // SAFETY: `info` is the `Arc<TapContext>` pointer passed to CGEventTapCreate, and `run_tap` keeps that Arc alive until the tap is invalidated, so the reference is valid for this callback.
    let context = unsafe { &*(info as *const TapContext) };
    if kind == ffi::EVENT_TAP_DISABLED_BY_TIMEOUT || kind == ffi::EVENT_TAP_DISABLED_BY_USER {
        let port = context.port.load(Ordering::SeqCst);
        if !port.is_null() {
            // SAFETY: `port` is the live tap port published by `run_tap`, which clears it before invalidating the tap.
            unsafe { ffi::CGEventTapEnable(port.cast(), true) };
        }
        return event;
    }
    if kind == ffi::EVENT_KEY_DOWN && !event.is_null() {
        // SAFETY: `event` was checked non-null and is borrowed for the duration of the callback.
        let (code, marker) = unsafe {
            (
                ffi::CGEventGetIntegerValueField(event, ffi::FIELD_KEYBOARD_KEYCODE),
                ffi::CGEventGetIntegerValueField(event, ffi::SOURCE_USER_DATA),
            )
        };
        if marker == ffi::SYNTHETIC_MARKER {
            return event;
        }
        // SAFETY: `event` was checked non-null and is borrowed for the duration of the callback.
        let flags = unsafe { ffi::CGEventGetFlags(event) };
        context.switch.on_key(&context.chord, code as u16, flags);
    }
    event
}

fn run_tap(context: Arc<TapContext>, ready: mpsc::Sender<HarnessResult<LoopHandle>>) {
    let info = Arc::as_ptr(&context) as *mut c_void;
    // SAFETY: `info` points at the TapContext kept alive by `context` until after the tap is invalidated at the end of this function, and `on_event` matches the CGEventTapCallBack signature.
    let port = unsafe {
        ffi::CGEventTapCreate(
            ffi::SESSION_EVENT_TAP,
            ffi::HEAD_INSERT,
            ffi::TAP_LISTEN_ONLY,
            1u64 << ffi::EVENT_KEY_DOWN,
            on_event,
            info,
        )
    };
    if port.is_null() {
        let _ = ready.send(Err(HarnessError::denied(
            "tcc",
            "the kill-switch event tap was refused; grant Input Monitoring or Accessibility",
        )));
        return;
    }
    context.port.store(port as *mut c_void, Ordering::SeqCst);
    // SAFETY: `port` is a non-null tap port owned by this function; the default allocator is always valid.
    let source = unsafe { CFMachPortCreateRunLoopSource(kCFAllocatorDefault, port, 0) };
    if source.is_null() {
        // SAFETY: `port` is owned here and is invalidated and released exactly once on this early-return path.
        unsafe {
            CFMachPortInvalidate(port);
            CFRelease(port as *const c_void);
        }
        let _ = ready.send(Err(HarnessError::internal(
            "CFMachPortCreateRunLoopSource returned null",
        )));
        return;
    }
    // SAFETY: `CFRunLoopGetCurrent` takes no arguments and returns this thread's run loop without transferring ownership.
    let run_loop = unsafe { CFRunLoopGetCurrent() };
    // SAFETY: `run_loop` is this thread's run loop and `source`/`port` are live objects owned by this function.
    unsafe {
        CFRunLoopAddSource(run_loop, source, kCFRunLoopCommonModes);
        ffi::CGEventTapEnable(port, true);
    }
    if ready.send(Ok(LoopHandle(run_loop))).is_ok() {
        // SAFETY: The run loop belongs to this thread and has the tap source attached; it returns when HotkeyGuard stops it.
        unsafe { CFRunLoopRun() };
    }
    context.port.store(ptr::null_mut(), Ordering::SeqCst);
    // SAFETY: The run loop has stopped and the port was unpublished, so no callback can observe `port`; `source` and `port` are each released exactly once.
    unsafe {
        ffi::CGEventTapEnable(port, false);
        CFMachPortInvalidate(port);
        CFRelease(source as *const c_void);
        CFRelease(port as *const c_void);
    }
    drop(context);
}

#[derive(Debug)]
pub struct HotkeyGuard {
    run_loop: LoopHandle,
    thread: Option<JoinHandle<()>>,
}

impl Drop for HotkeyGuard {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        for _ in 0..STOP_ATTEMPTS {
            // SAFETY: `run_loop` belongs to the tap thread, which is still alive (it is joined below), and CFRunLoopStop is thread-safe.
            unsafe { CFRunLoopStop(self.run_loop.0) };
            if thread.is_finished() {
                let _ = thread.join();
                return;
            }
            thread::sleep(STOP_POLL);
        }
    }
}

pub fn register_hotkey(switch: AtomicKillSwitch, chord: KeyChord) -> HarnessResult<HotkeyGuard> {
    let context = Arc::new(TapContext {
        switch,
        chord,
        port: AtomicPtr::new(ptr::null_mut()),
    });
    let (ready, started) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("lattice-kill-switch".to_string())
        .spawn(move || run_tap(context, ready))
        .map_err(|error| HarnessError::internal(format!("spawn kill-switch thread: {error}")))?;
    match started.recv_timeout(START_TIMEOUT) {
        Ok(Ok(run_loop)) => Ok(HotkeyGuard {
            run_loop,
            thread: Some(thread),
        }),
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(error)
        }
        Err(_) => Err(HarnessError::Timeout {
            operation: "kill-switch event tap start".to_string(),
            millis: START_TIMEOUT.as_millis() as u64,
        }),
    }
}
