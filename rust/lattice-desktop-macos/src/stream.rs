//! A short-lived stream of one small region, for watching what an action does.

use std::ffi::c_void;
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use block2::RcBlock;
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::GrabPlan;
use lattice_harness_api::{HarnessError, HarnessResult};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, NSObject};
use objc2::{define_class, msg_send, AnyThread, ClassType, DefinedClass};

use crate::ffi;
use crate::sck::{
    backend, class, configuration, content_filter, error_text, shareable_content, wait, Sendable,
};

const FRAMES_PER_SECOND: i32 = 60;
const QUEUE_DEPTH: isize = 3;
const MAX_PIXELS: u64 = 1024 * 1024;
const FIRST_FRAME: Duration = Duration::from_millis(400);
const IDLE: Duration = Duration::from_secs(2);
const OUTPUT_SCREEN: isize = 0;
const TIME_VALID: u32 = 1;

#[derive(Default)]
struct Shelf {
    newest: Mutex<(Option<Frame>, bool)>,
    arrived: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shelf {
    fn put(&self, frame: Frame) {
        lock(&self.newest).0 = Some(frame);
        self.arrived.notify_all();
    }

    fn end(&self) {
        lock(&self.newest).1 = true;
        self.arrived.notify_all();
    }

    fn newest(&self, limit: Duration) -> Option<Frame> {
        let waiting = |state: &mut (Option<Frame>, bool)| state.0.is_none() && !state.1;
        let (state, _) = self
            .arrived
            .wait_timeout_while(lock(&self.newest), limit, waiting)
            .unwrap_or_else(PoisonError::into_inner);
        state.0.clone().filter(|_| !state.1)
    }
}

fn pixels(sample: *mut c_void) -> Option<Frame> {
    if sample.is_null() {
        return None;
    }
    // SAFETY: `sample` is a live sample buffer lent to the output callback; the image it returns lives as long.
    let image = unsafe { ffi::CMSampleBufferGetImageBuffer(sample) };
    if image.is_null() {
        return None;
    }
    // SAFETY: `image` is a live pixel buffer. It is locked for reading before its memory is borrowed, the slice covers exactly the rows it reports and is copied before the unlock.
    unsafe {
        if ffi::CVPixelBufferGetPixelFormatType(image) != ffi::PIXEL_BGRA
            || ffi::CVPixelBufferLockBaseAddress(image, ffi::LOCK_READ_ONLY) != 0
        {
            return None;
        }
        let stride = ffi::CVPixelBufferGetBytesPerRow(image);
        let (width, height) = (
            ffi::CVPixelBufferGetWidth(image),
            ffi::CVPixelBufferGetHeight(image),
        );
        let base = ffi::CVPixelBufferGetBaseAddress(image).cast::<u8>();
        let frame = (!base.is_null())
            .then(|| std::slice::from_raw_parts(base, stride * height))
            .and_then(|bytes| {
                Frame::from_bgra(
                    u32::try_from(width).ok()?,
                    u32::try_from(height).ok()?,
                    stride,
                    bytes,
                )
                .ok()
            });
        ffi::CVPixelBufferUnlockBaseAddress(image, ffi::LOCK_READ_ONLY);
        frame
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the methods below match the SCStreamOutput and SCStreamDelegate selectors.
    #[unsafe(super(NSObject))]
    #[ivars = Arc<Shelf>]
    struct Output;

    impl Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn output(&self, _stream: *mut AnyObject, sample: *mut c_void, kind: isize) {
            if kind == OUTPUT_SCREEN {
                if let Some(frame) = pixels(sample) {
                    self.ivars().put(frame);
                }
            }
        }

        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: *mut AnyObject, _error: *mut AnyObject) {
            self.ivars().end();
        }
    }
);

impl Output {
    fn new(shelf: Arc<Shelf>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shelf);
        // SAFETY: `this` is a fresh instance with its ivars set, and NSObject's `init` takes no arguments.
        unsafe { msg_send![super(this), init] }
    }

    /// The class says that it conforms to the protocols it implements.
    fn declare() {
        let own: *const AnyClass = Self::class();
        for name in [c"SCStreamOutput", c"SCStreamDelegate"] {
            if let Some(protocol) = AnyProtocol::get(name) {
                // SAFETY: `own` is a registered class, `protocol` a registered protocol, and adding one twice is a no-op.
                unsafe { objc2::ffi::class_addProtocol(own.cast_mut(), protocol) };
            }
        }
    }
}

struct Live {
    plan: GrabPlan,
    shelf: Arc<Shelf>,
    stream: Sendable<Retained<AnyObject>>,
    _output: Sendable<Retained<Output>>,
    used: Instant,
}

impl Drop for Live {
    fn drop(&mut self) {
        let done: *const c_void = std::ptr::null();
        // SAFETY: `stream` is a live SCStream, and the completion handler may be nil.
        unsafe {
            let _: () = msg_send![&*self.stream.0, stopCaptureWithCompletionHandler: done.cast::<block2::Block<dyn Fn(*mut AnyObject)>>()];
        }
    }
}

fn start(plan: &GrabPlan) -> HarnessResult<Live> {
    let content = shareable_content()?;
    let filter = content_filter(&content, plan)?;
    let config = configuration(plan)?;
    let interval = ffi::CmTime {
        value: 1,
        timescale: FRAMES_PER_SECOND,
        flags: TIME_VALID,
        epoch: 0,
    };
    // SAFETY: `config` is a live SCStreamConfiguration and each setter takes the plain value passed.
    unsafe {
        let _: () = msg_send![&*config, setPixelFormat: ffi::PIXEL_BGRA];
        let _: () = msg_send![&*config, setMinimumFrameInterval: interval];
        let _: () = msg_send![&*config, setQueueDepth: QUEUE_DEPTH];
    }
    Output::declare();
    let shelf = Arc::new(Shelf::default());
    let output = Output::new(shelf.clone());
    let stream_class = class(c"SCStream")?;
    // SAFETY: `stream_class` is SCStream and `alloc` returns an uninitialised instance that is initialised just below.
    let allocated: Allocated<AnyObject> = unsafe { msg_send![stream_class, alloc] };
    // SAFETY: `allocated` is a fresh SCStream and the filter, configuration and delegate are live objects of the expected types.
    let stream: Option<Retained<AnyObject>> = unsafe {
        msg_send![allocated, initWithFilter: &*filter, configuration: &*config, delegate: &*output]
    };
    let stream = stream.ok_or_else(|| backend("SCStream init returned nil", false))?;
    // SAFETY: the label is NUL-terminated and null attributes ask for a serial queue, returned at +1 or null.
    let queue = unsafe {
        Retained::from_raw(ffi::dispatch_queue_create(
            c"ai.lattice.control.frames".as_ptr(),
            std::ptr::null_mut(),
        ))
    }
    .ok_or_else(|| HarnessError::internal("dispatch_queue_create returned null"))?;
    let mut error: *mut AnyObject = std::ptr::null_mut();
    // SAFETY: `stream`, `output` and `queue` are live objects, and `error` is a writable out-pointer to an autoreleased NSError.
    let added: bool = unsafe {
        msg_send![
            &*stream,
            addStreamOutput: &*output,
            type: OUTPUT_SCREEN,
            sampleHandlerQueue: &*queue,
            error: &mut error
        ]
    };
    if !added {
        return Err(backend(error_text(error), false));
    }
    let (sender, receiver) = mpsc::channel();
    let started = RcBlock::new(move |error: *mut AnyObject| {
        let result = if error.is_null() {
            Ok(Sendable(()))
        } else {
            Err(error_text(error))
        };
        let _ = sender.send(result);
    });
    // SAFETY: `stream` is a live SCStream and the block matches the (error) completion handler; the callee copies it.
    unsafe {
        let _: () = msg_send![&*stream, startCaptureWithCompletionHandler: &*started];
    }
    let live = Live {
        plan: plan.clone(),
        shelf,
        stream: Sendable(stream),
        _output: Sendable(output),
        used: Instant::now(),
    };
    wait(receiver, "SCStream")?;
    Ok(live)
}

/// Keeps one stream open while the same region is read again and again.
#[derive(Default)]
pub(crate) struct LiveRegion {
    live: Arc<Mutex<Option<Live>>>,
}

impl LiveRegion {
    /// The newest frame of the region. The first call opens the stream, which
    /// closes itself soon after the last one.
    pub(crate) fn newest(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        if u64::from(plan.width) * u64::from(plan.height) > MAX_PIXELS {
            return Err(HarnessError::invalid("a region too large to stream"));
        }
        let mut slot = lock(&self.live);
        if slot.as_ref().is_some_and(|live| &live.plan != plan) {
            *slot = None;
        }
        if slot.is_none() {
            *slot = Some(start(plan)?);
            let shared = Arc::downgrade(&self.live);
            thread::spawn(move || loop {
                thread::sleep(IDLE / 2);
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                let mut slot = lock(&shared);
                if slot.as_ref().is_none_or(|live| live.used.elapsed() >= IDLE) {
                    *slot = None;
                    return;
                }
            });
        }
        let frame = slot.as_mut().and_then(|live| {
            live.used = Instant::now();
            live.shelf.newest(FIRST_FRAME)
        });
        if frame.is_none() {
            *slot = None;
        }
        frame.ok_or_else(|| backend("the stream gave no frame", true))
    }
}
