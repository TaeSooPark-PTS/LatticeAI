//! Listening to input events without being able to change them.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicI64, AtomicPtr, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use core_foundation_sys::base::{kCFAllocatorDefault, CFRelease, CFRetain};
use core_foundation_sys::mach_port::{CFMachPortCreateRunLoopSource, CFMachPortInvalidate};
use core_foundation_sys::runloop::{
    kCFRunLoopCommonModes, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRef, CFRunLoopRun,
    CFRunLoopStop,
};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::ffi;
use lattice_control_core::chord::KeyChord;
use lattice_control_core::port::InputWatch;
use lattice_control_core::AtomicKillSwitch;

const START_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_POLL: Duration = Duration::from_millis(10);
const STOP_ATTEMPTS: u32 = 200;

/// What a tap reports about one input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub kind: u32,
    pub key: u16,
    pub flags: u64,
    pub marker: i64,
    /// The process that posted it, which is 0 for a real device.
    pub source: i64,
}

type Handler = Box<dyn Fn(Seen) + Send + Sync>;

struct TapContext {
    handler: Handler,
    port: AtomicPtr<c_void>,
}

/// A run loop that stays valid after its thread has ended.
#[derive(Debug)]
struct LoopHandle(CFRunLoopRef);

impl LoopHandle {
    fn of_this_thread() -> Self {
        // SAFETY: `CFRunLoopGetCurrent` returns this thread's live run loop, and the retain adds the reference that `drop` gives back.
        Self(
            unsafe { CFRetain(CFRunLoopGetCurrent().cast()) }
                .cast_mut()
                .cast(),
        )
    }
}

impl Drop for LoopHandle {
    fn drop(&mut self) {
        // SAFETY: `of_this_thread` took this reference, and it is released exactly once.
        unsafe { CFRelease(self.0.cast()) };
    }
}

// SAFETY: CFRunLoopRef is only used from other threads to call CFRunLoopStop, which Apple documents as thread-safe.
unsafe impl Send for LoopHandle {}
// SAFETY: a shared reference offers only the same thread-safe CFRunLoopStop.
unsafe impl Sync for LoopHandle {}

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
    if !event.is_null() {
        // SAFETY: `event` was checked non-null and is borrowed for the duration of the callback.
        let field = |field| unsafe { ffi::CGEventGetIntegerValueField(event, field) };
        // SAFETY: `event` was checked non-null and is borrowed for the duration of the callback.
        let flags = unsafe { ffi::CGEventGetFlags(event) };
        (context.handler)(Seen {
            kind,
            key: field(ffi::FIELD_KEYBOARD_KEYCODE) as u16,
            flags,
            marker: field(ffi::SOURCE_USER_DATA),
            source: field(ffi::SOURCE_UNIX_PID),
        });
    }
    event
}

fn run_tap(context: Arc<TapContext>, mask: u64, ready: mpsc::Sender<HarnessResult<LoopHandle>>) {
    let info = Arc::as_ptr(&context) as *mut c_void;
    // SAFETY: `info` points at the TapContext kept alive by `context` until after the tap is invalidated at the end of this function, and `on_event` matches the CGEventTapCallBack signature.
    let port = unsafe {
        ffi::CGEventTapCreate(
            ffi::SESSION_EVENT_TAP,
            ffi::HEAD_INSERT,
            ffi::TAP_LISTEN_ONLY,
            mask,
            on_event,
            info,
        )
    };
    if port.is_null() {
        let _ = ready.send(Err(HarnessError::denied(
            "tcc",
            "watching the input was refused; grant Input Monitoring or Accessibility",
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
    let run_loop = LoopHandle::of_this_thread();
    // SAFETY: `run_loop` is this thread's run loop and `source`/`port` are live objects owned by this function.
    unsafe {
        CFRunLoopAddSource(run_loop.0, source, kCFRunLoopCommonModes);
        ffi::CGEventTapEnable(port, true);
    }
    if ready.send(Ok(run_loop)).is_ok() {
        // SAFETY: The run loop belongs to this thread and has the tap source attached; it returns when TapGuard stops it.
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
pub struct TapGuard {
    run_loop: LoopHandle,
    thread: Option<JoinHandle<()>>,
}

impl Drop for TapGuard {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        for _ in 0..STOP_ATTEMPTS {
            if thread.is_finished() {
                let _ = thread.join();
                return;
            }
            // SAFETY: `run_loop` holds its own reference, so it is live even if the tap thread has just ended, and CFRunLoopStop is thread-safe.
            unsafe { CFRunLoopStop(self.run_loop.0) };
            thread::sleep(STOP_POLL);
        }
    }
}

/// Calls `handler` for every event of `kinds` until the guard is dropped.
pub fn listen(
    name: &str,
    kinds: &[u32],
    handler: impl Fn(Seen) + Send + Sync + 'static,
) -> HarnessResult<TapGuard> {
    let context = Arc::new(TapContext {
        handler: Box::new(handler),
        port: AtomicPtr::new(ptr::null_mut()),
    });
    let mask = kinds.iter().fold(0, |mask, kind| mask | 1u64 << kind);
    let (ready, started) = mpsc::channel();
    let thread = thread::Builder::new()
        .name(name.to_string())
        .spawn(move || run_tap(context, mask, ready))
        .map_err(|error| HarnessError::internal(format!("spawn {name}: {error}")))?;
    match started.recv_timeout(START_TIMEOUT) {
        Ok(Ok(run_loop)) => Ok(TapGuard {
            run_loop,
            thread: Some(thread),
        }),
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(error)
        }
        Err(_) => Err(HarnessError::Timeout {
            operation: format!("{name} start"),
            millis: START_TIMEOUT.as_millis() as u64,
        }),
    }
}

/// Engages `switch` when `chord` is pressed by anyone.
pub fn register_hotkey(switch: AtomicKillSwitch, chord: KeyChord) -> HarnessResult<TapGuard> {
    listen("lattice-kill-switch", &[ffi::EVENT_KEY_DOWN], move |seen| {
        switch.on_key(&chord, seen.key, seen.flags);
    })
}

/// Presses and wheel turns. Moving the pointer or letting go is no sign that a
/// person took over.
const PERSON: [u32; 5] = [
    ffi::EVENT_LEFT_DOWN,
    ffi::EVENT_RIGHT_DOWN,
    ffi::EVENT_OTHER_DOWN,
    ffi::EVENT_KEY_DOWN,
    ffi::EVENT_SCROLL,
];

/// Reports the marker of every press until the guard is dropped.
pub fn watch_person(watch: InputWatch) -> HarnessResult<TapGuard> {
    listen("lattice-input-watch", &PERSON, move |seen| {
        watch(seen.marker)
    })
}

/// Where the last press or release came from.
pub struct LastInput {
    source: Arc<AtomicI64>,
    _tap: TapGuard,
}

const NOTHING: i64 = -1;

impl LastInput {
    pub fn watch() -> HarnessResult<Self> {
        let source = Arc::new(AtomicI64::new(NOTHING));
        let seen_by = source.clone();
        let kinds = [
            ffi::EVENT_LEFT_DOWN,
            ffi::EVENT_LEFT_UP,
            ffi::EVENT_KEY_DOWN,
        ];
        let tap = listen("lattice-panel-watch", &kinds, move |seen| {
            let foreign = seen.source != 0 || seen.marker != 0;
            seen_by.store(i64::from(foreign), Ordering::SeqCst);
        })?;
        Ok(Self { source, _tap: tap })
    }

    pub fn forget(&self) {
        self.source.store(NOTHING, Ordering::SeqCst);
    }

    /// Whether the last event since [`Self::forget`] came from a real device.
    pub fn was_hardware(&self) -> bool {
        self.source.load(Ordering::SeqCst) == 0
    }
}
