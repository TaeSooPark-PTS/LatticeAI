//! Pictures of the shared window, as they come from PipeWire.
//!
//! The library is opened when it is needed, so the program also starts where
//! PipeWire is missing.

use std::cell::UnsafeCell;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::os::fd::{IntoRawFd, OwnedFd};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::geometry::Pixel;
use crate::pixels::Picture;
use crate::pod::{self, Colors, Format};

const FIRST_PICTURE: Duration = Duration::from_secs(5);
const LIBRARY: &CStr = c"libpipewire-0.3.so.0";
const ABOUT: &CStr =
    c"{ media.type = Video, media.category = Capture, media.role = Screen, node.name = lattice-ai }";
const PIXEL: usize = 4;

#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    fd: i64,
    offset: u32,
    size: u32,
    data: *mut c_void,
    chunk: *mut Chunk,
}

#[repr(C)]
struct Meta {
    kind: u32,
    size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct Content {
    metas: u32,
    datas: u32,
    meta: *mut Meta,
    data: *mut Data,
}

#[repr(C)]
struct Buffer {
    content: *mut Content,
    user: *mut c_void,
    size: u64,
    requested: u64,
    time: u64,
}

#[repr(C)]
struct Events {
    version: u32,
    destroy: Option<extern "C" fn(*mut c_void)>,
    state_changed: Option<extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    control_info: Option<extern "C" fn(*mut c_void, u32, *const c_void)>,
    io_changed: Option<extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    param_changed: Option<extern "C" fn(*mut c_void, u32, *const u8)>,
    add_buffer: Option<extern "C" fn(*mut c_void, *mut Buffer)>,
    remove_buffer: Option<extern "C" fn(*mut c_void, *mut Buffer)>,
    process: Option<extern "C" fn(*mut c_void)>,
    drained: Option<extern "C" fn(*mut c_void)>,
    command: Option<extern "C" fn(*mut c_void, *const c_void)>,
    trigger_done: Option<extern "C" fn(*mut c_void)>,
}

static EVENTS: Events = Events {
    version: 2,
    destroy: None,
    state_changed: Some(state_changed),
    control_info: None,
    io_changed: None,
    param_changed: Some(param_changed),
    add_buffer: None,
    remove_buffer: Some(remove_buffer),
    process: Some(process),
    drained: None,
    command: None,
    trigger_done: None,
};

const ERROR: c_int = -1;
const UNCONNECTED: c_int = 0;
const INPUT: c_int = 0;
const AUTOCONNECT: u32 = 1;
const MAP_BUFFERS: u32 = 1 << 2;
const DONT_RECONNECT: u32 = 1 << 7;
const CORRUPTED: i32 = 1;
const HEADER_CORRUPTED: u32 = 2;

type Pods = *const *const u8;
type Any = *mut c_void;

/// Declares the functions of the library and finds them by their names.
macro_rules! library {
    ($($name:ident: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        struct Library {
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl Library {
            fn find() -> Option<Self> {
                // SAFETY: the name ends with a zero, and loading runs only the library's own start.
                let library = unsafe { libc::dlopen(LIBRARY.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
                if library.is_null() {
                    return None;
                }
                let find = |name: &CStr| {
                    // SAFETY: the library stays open for good, and the name ends with a zero.
                    let found = unsafe { libc::dlsym(library, name.as_ptr()) };
                    (!found.is_null()).then_some(found)
                };
                Some(Self {
                    $($name: {
                        let found = find(CStr::from_bytes_with_nul(concat!("pw_", stringify!($name), "\0").as_bytes()).ok()?)?;
                        // SAFETY: the library's header declares this name with this type.
                        unsafe { std::mem::transmute::<Any, unsafe extern "C" fn($($argument),*) $(-> $result)?>(found) }
                    },)*
                })
            }
        }
    };
}

library! {
    init: fn(*mut c_int, *mut c_void);
    thread_loop_new: fn(*const c_char, *const c_void) -> Any;
    thread_loop_get_loop: fn(Any) -> Any;
    thread_loop_start: fn(Any) -> c_int;
    thread_loop_stop: fn(Any);
    thread_loop_destroy: fn(Any);
    thread_loop_lock: fn(Any);
    thread_loop_unlock: fn(Any);
    context_new: fn(Any, Any, usize) -> Any;
    context_destroy: fn(Any);
    context_connect_fd: fn(Any, c_int, Any, usize) -> Any;
    core_disconnect: fn(Any) -> c_int;
    properties_new_string: fn(*const c_char) -> Any;
    stream_new: fn(Any, *const c_char, Any) -> Any;
    stream_destroy: fn(Any);
    stream_add_listener: fn(Any, *mut c_void, *const Events, *mut c_void);
    stream_connect: fn(Any, c_int, u32, u32, Pods, u32) -> c_int;
    stream_update_params: fn(Any, Pods, u32) -> c_int;
    stream_dequeue_buffer: fn(Any) -> *mut Buffer;
    stream_queue_buffer: fn(Any, *mut Buffer) -> c_int;
}

fn library() -> HarnessResult<&'static Library> {
    static FOUND: OnceLock<Option<Library>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let library = Library::find()?;
            // SAFETY: both arguments may be missing, and this runs only once.
            unsafe { (library.init)(null_mut(), null_mut()) };
            Some(library)
        })
        .as_ref()
        .ok_or_else(|| HarnessError::unsupported("screen pictures without PipeWire"))
}

/// What is known without the loop's lock.
#[derive(Debug, Clone, Default)]
pub(crate) struct Seen {
    /// Counts the pictures.
    pub(crate) pictures: u64,
    /// The size of the window in pixels.
    pub(crate) size: (u32, u32),
    /// Where the pointer is in the window. `None` while it is elsewhere.
    pub(crate) pointer: Option<Pixel>,
    /// Counts the changes of the pointer's place.
    pub(crate) moves: u64,
    ended: Option<String>,
}

type OnMove = Box<dyn Fn(Option<Pixel>) + Send + Sync>;

struct Shown {
    seen: Mutex<Seen>,
    changed: Condvar,
    on_move: OnMove,
}

impl Shown {
    fn lock(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Seen)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    fn moved_to(&self, place: Option<Pixel>) {
        let moved = {
            let mut seen = self.lock();
            let moved = seen.pointer != place;
            if moved {
                seen.pointer = place;
                seen.moves += 1;
            }
            moved
        };
        if moved {
            self.changed.notify_all();
            (self.on_move)(place);
        }
    }
}

/// What the loop's thread works on. Only touched while its lock is held.
struct Inner {
    library: &'static Library,
    stream: Any,
    format: Option<Format>,
    held: *mut Buffer,
    /// The part of the held picture that shows the window.
    part: PixelRect,
    shown: Arc<Shown>,
}

/// A stream of pictures of one window.
pub(crate) struct Pictures {
    library: &'static Library,
    thread: Any,
    context: Any,
    core: Any,
    stream: Any,
    inner: Box<UnsafeCell<Inner>>,
    _listener: Box<UnsafeCell<[u64; 6]>>,
    shown: Arc<Shown>,
}

// SAFETY: every use of the pointers holds the loop's lock, and PipeWire allows that from any thread.
unsafe impl Send for Pictures {}
// SAFETY: as above, the loop's lock lets only one thread in at a time.
unsafe impl Sync for Pictures {}

fn broken(what: &str) -> HarnessError {
    HarnessError::backend("pipewire", what.to_string(), true)
}

fn pointers(pods: &[Vec<u64>]) -> Vec<*const u8> {
    pods.iter().map(|pod| pod.as_ptr().cast()).collect()
}

/// Puts the bytes where eight-byte numbers may start, as the library expects.
fn aligned(pods: impl IntoIterator<Item = Vec<u8>>) -> Vec<Vec<u64>> {
    pods.into_iter()
        .map(|pod| {
            pod.chunks(8)
                .map(|part| {
                    let mut whole = [0u8; 8];
                    whole[..part.len()].copy_from_slice(part);
                    u64::from_ne_bytes(whole)
                })
                .collect()
        })
        .collect()
}

impl Pictures {
    /// Joins the stream `node` through the connection that the portal opened.
    pub(crate) fn open(
        connection: OwnedFd,
        node: u32,
        on_move: impl Fn(Option<Pixel>) + Send + Sync + 'static,
    ) -> HarnessResult<Self> {
        let library = library()?;
        // SAFETY: the name ends with a zero, and no settings are given.
        let thread = unsafe { (library.thread_loop_new)(c"lattice-pictures".as_ptr(), null()) };
        if thread.is_null() {
            return Err(broken("no thread for the pictures"));
        }
        let shown = Arc::new(Shown {
            seen: Mutex::default(),
            changed: Condvar::new(),
            on_move: Box::new(on_move),
        });
        let mut pictures = Self {
            library,
            thread,
            context: null_mut(),
            core: null_mut(),
            stream: null_mut(),
            inner: Box::new(UnsafeCell::new(Inner {
                library,
                stream: null_mut(),
                format: None,
                held: null_mut(),
                part: PixelRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                shown: shown.clone(),
            })),
            _listener: Box::new(UnsafeCell::new([0; 6])),
            shown,
        };
        // SAFETY: the loop is alive and does not run yet, so nothing else uses it.
        pictures.context =
            unsafe { (library.context_new)((library.thread_loop_get_loop)(thread), null_mut(), 0) };
        if pictures.context.is_null() {
            return Err(broken("no context for the pictures"));
        }
        // SAFETY: the context is alive and takes over the connection.
        pictures.core = unsafe {
            (library.context_connect_fd)(pictures.context, connection.into_raw_fd(), null_mut(), 0)
        };
        if pictures.core.is_null() {
            return Err(broken("the picture service did not answer"));
        }
        // SAFETY: the core is alive, and both texts end with a zero.
        pictures.stream = unsafe {
            (library.stream_new)(
                pictures.core,
                c"lattice-ai".as_ptr(),
                (library.properties_new_string)(ABOUT.as_ptr()),
            )
        };
        if pictures.stream.is_null() {
            return Err(broken("no stream for the pictures"));
        }
        pictures.inner.get_mut().stream = pictures.stream;
        let offers = aligned([pod::offer(true), pod::offer(false)]);
        let offers = pointers(&offers);
        // SAFETY: the listener and its data live in boxes that outlast the stream, and the library copies the offers.
        let started = unsafe {
            (library.stream_add_listener)(
                pictures.stream,
                pictures._listener.get().cast(),
                &EVENTS,
                pictures.inner.get().cast(),
            );
            (library.stream_connect)(
                pictures.stream,
                INPUT,
                node,
                AUTOCONNECT | MAP_BUFFERS | DONT_RECONNECT,
                offers.as_ptr(),
                offers.len() as u32,
            ) >= 0
                && (library.thread_loop_start)(thread) >= 0
        };
        if !started {
            return Err(broken("the pictures did not start"));
        }
        let first = pictures.wait(FIRST_PICTURE, |seen| seen.pictures > 0);
        first
            .map(|_| pictures)
            .ok_or_else(|| broken("no picture of the shared window came"))
    }

    pub(crate) fn seen(&self) -> Seen {
        self.shown.lock().clone()
    }

    /// Why no more pictures come, once that is so.
    pub(crate) fn check(&self) -> HarnessResult<()> {
        match &self.shown.lock().ended {
            Some(reason) => Err(broken(reason)),
            None => Ok(()),
        }
    }

    /// Waits until `enough` holds, or gives up after `limit`.
    pub(crate) fn wait(&self, limit: Duration, enough: impl Fn(&Seen) -> bool) -> Option<Seen> {
        let deadline = Instant::now() + limit;
        let mut seen = self.shown.lock();
        loop {
            if seen.ended.is_some() {
                return None;
            }
            if enough(&seen) {
                return Some(seen.clone());
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            seen = self
                .shown
                .changed
                .wait_timeout(seen, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Copies the newest picture of the window.
    pub(crate) fn picture(&self) -> HarnessResult<(Picture, Colors)> {
        self.check()?;
        // SAFETY: the loop runs, and its lock is given back right after the copy.
        unsafe { (self.library.thread_loop_lock)(self.thread) };
        // SAFETY: the lock is held, so the loop's thread does not touch the state.
        let copied = unsafe { &mut *self.inner.get() }.copy();
        // SAFETY: this thread took the lock above.
        unsafe { (self.library.thread_loop_unlock)(self.thread) };
        copied
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        // SAFETY: the loop is stopped first, so nothing else uses what is taken down, each once.
        unsafe {
            (self.library.thread_loop_stop)(self.thread);
            if !self.stream.is_null() {
                (self.library.stream_destroy)(self.stream);
            }
            if !self.core.is_null() {
                (self.library.core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (self.library.context_destroy)(self.context);
            }
            (self.library.thread_loop_destroy)(self.thread);
        }
    }
}

/// Memory of a picture that is mapped only while it is copied.
struct Mapped {
    start: *mut c_void,
    length: usize,
    fd: c_int,
}

const SYNC: libc::c_ulong = 0x4008_6200;
const SYNC_READ: u64 = 1;
const SYNC_END: u64 = 1 << 2;

impl Mapped {
    fn new(data: &Data) -> Option<Self> {
        let fd = c_int::try_from(data.fd).ok()?;
        let length = data.offset as usize + data.size as usize;
        // SAFETY: a new mapping that is only read; its place is left to the kernel.
        let start =
            unsafe { libc::mmap(null_mut(), length, libc::PROT_READ, libc::MAP_SHARED, fd, 0) };
        (start != libc::MAP_FAILED).then_some(Self { start, length, fd })
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: this is the mapping made above, which nothing uses any more.
        unsafe { libc::munmap(self.start, self.length) };
    }
}

/// Tells the driver of the graphics card that its memory is read.
fn sync(fd: c_int, step: u64) {
    // SAFETY: the driver reads one number and changes no memory of this program.
    unsafe { libc::ioctl(fd, SYNC as _, &step) };
}

impl Inner {
    fn give_back(&mut self) {
        if !self.held.is_null() {
            // SAFETY: the buffer was taken from this stream and is given back once.
            unsafe { (self.library.stream_queue_buffer)(self.stream, self.held) };
            self.held = null_mut();
        }
    }

    fn update(&self, params: impl IntoIterator<Item = Vec<u8>>) {
        let params = aligned(params);
        let params = pointers(&params);
        // SAFETY: the stream is alive, and the library copies the pods.
        unsafe {
            (self.library.stream_update_params)(self.stream, params.as_ptr(), params.len() as u32)
        };
    }

    /// Reads what came with a buffer and says whether it holds a new picture.
    fn read(&mut self, content: &Content) -> bool {
        let Some(format) = self.format else {
            return false;
        };
        let mut part = PixelRect {
            x: 0,
            y: 0,
            width: format.width,
            height: format.height,
        };
        let mut whole = true;
        for index in 0..content.metas as usize {
            // SAFETY: the library fills this many entries, and the buffer is still taken.
            let meta = unsafe { &*content.meta.add(index) };
            let words = meta.size as usize / 4;
            if meta.data.is_null() {
                continue;
            }
            // SAFETY: the entry's data has this many bytes and starts where numbers may.
            let data = unsafe { std::slice::from_raw_parts(meta.data.cast::<i32>(), words.min(8)) };
            match (meta.kind, data) {
                (pod::HEADER, [flags, ..]) => whole = *flags as u32 & HEADER_CORRUPTED == 0,
                (pod::CROP, [x, y, width, height, ..]) => {
                    let inside = PixelRect {
                        x: i64::from(*x),
                        y: i64::from(*y),
                        width: *width as u32,
                        height: *height as u32,
                    };
                    if inside.width > 0
                        && inside.height > 0
                        && crate::geometry::covers(part, inside)
                    {
                        part = inside;
                    }
                }
                (pod::CURSOR, [id, _, x, y, ..]) => {
                    let place = (*id != 0).then_some(Pixel {
                        x: i64::from(*x),
                        y: i64::from(*y),
                    });
                    self.shown.moved_to(place);
                }
                _ => {}
            }
        }
        if content.datas == 0 || !whole {
            return false;
        }
        // SAFETY: at least one entry is there, and its chunk belongs to the taken buffer.
        let filled = unsafe {
            let chunk = (*content.data).chunk;
            !chunk.is_null() && (*chunk).size > 0 && (*chunk).flags & CORRUPTED == 0
        };
        if filled {
            self.part = part;
        }
        filled
    }

    fn copy(&mut self) -> HarnessResult<(Picture, Colors)> {
        let format = self.format.filter(|_| !self.held.is_null());
        let Some(format) = format else {
            return Err(broken("no picture of the shared window yet"));
        };
        // SAFETY: a held buffer stays valid until it is given back or removed.
        let (data, chunk) = unsafe {
            let data = &*(*(*self.held).content).data;
            (data, &*data.chunk)
        };
        let row = self.part.width as usize * PIXEL;
        let stride = usize::try_from(chunk.stride).unwrap_or(0);
        let start =
            chunk.offset as usize + self.part.y as usize * stride + self.part.x as usize * PIXEL;
        let needed = start + (self.part.height as usize - 1) * stride + row;
        if stride < row || needed > data.size as usize {
            return Err(broken("a picture that does not fit its memory"));
        }
        let mapped = if data.data.is_null() {
            let mapped = Mapped::new(data);
            if mapped.is_none() {
                self.update([pod::offer(false)]);
                return Err(broken(
                    "the picture's memory cannot be read; trying another",
                ));
            }
            mapped
        } else {
            None
        };
        let base: *const u8 = match &mapped {
            // SAFETY: the picture starts this far into the mapping, which is longer.
            Some(mapped) => unsafe { mapped.start.cast::<u8>().add(data.offset as usize) },
            None => data.data.cast(),
        };
        let fd = mapped
            .as_ref()
            .map(|mapped| mapped.fd)
            .or(c_int::try_from(data.fd).ok())
            .filter(|_| data.kind == pod::DMA_BUF);
        if let Some(fd) = fd {
            sync(fd, SYNC_READ);
        }
        // SAFETY: the memory has at least `needed` bytes, as checked above.
        let bytes = unsafe { std::slice::from_raw_parts(base, needed) };
        let mut picture = Vec::with_capacity(row * self.part.height as usize);
        for line in bytes[start..].chunks(stride) {
            picture.extend_from_slice(&line[..row]);
        }
        if let Some(fd) = fd {
            sync(fd, SYNC_READ | SYNC_END);
        }
        Ok((
            Picture {
                width: self.part.width,
                height: self.part.height,
                bytes: picture,
            },
            format.colors,
        ))
    }
}

/// Finds the state behind a callback.
///
/// # Safety
///
/// `data` is what was given to `stream_add_listener`, and the loop's thread
/// calls this, so nothing else uses the state.
unsafe fn state<'a>(data: *mut c_void) -> &'a mut Inner {
    // SAFETY: the caller promises that the pointer is that of the living state.
    unsafe { &mut *data.cast::<Inner>() }
}

extern "C" fn state_changed(data: *mut c_void, _: c_int, state_now: c_int, error: *const c_char) {
    if state_now > UNCONNECTED {
        return;
    }
    // SAFETY: PipeWire calls this from its loop with the listener's own data.
    let inner = unsafe { state(data) };
    let reason = if state_now == ERROR && !error.is_null() {
        // SAFETY: PipeWire gives a text that ends with a zero and lives during the call.
        unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned()
    } else {
        "the sharing of the window has ended".to_string()
    };
    inner.shown.change(|seen| {
        seen.ended.get_or_insert(reason);
    });
    inner.shown.moved_to(None);
}

extern "C" fn param_changed(data: *mut c_void, id: u32, param: *const u8) {
    if id != pod::SET_FORMAT {
        return;
    }
    // SAFETY: PipeWire calls this from its loop with the listener's own data.
    let inner = unsafe { state(data) };
    inner.give_back();
    inner.format = None;
    if param.is_null() {
        return;
    }
    // SAFETY: a pod starts with its size, and that many bytes follow its head.
    let bytes = unsafe {
        let size = param.cast::<u32>().read() as usize;
        std::slice::from_raw_parts(param, size + 8)
    };
    inner.format = Format::read(bytes);
    if let Some(format) = &inner.format {
        inner.update(pod::wishes(format));
    }
}

extern "C" fn remove_buffer(data: *mut c_void, buffer: *mut Buffer) {
    // SAFETY: PipeWire calls this from its loop with the listener's own data.
    let inner = unsafe { state(data) };
    if inner.held == buffer {
        inner.held = null_mut();
    }
}

extern "C" fn process(data: *mut c_void) {
    // SAFETY: PipeWire calls this from its loop with the listener's own data.
    let inner = unsafe { state(data) };
    let mut fresh = false;
    loop {
        // SAFETY: the stream is alive while its loop calls back.
        let buffer = unsafe { (inner.library.stream_dequeue_buffer)(inner.stream) };
        if buffer.is_null() {
            break;
        }
        // SAFETY: a taken buffer has a content until it is given back.
        let content = unsafe { &*(*buffer).content };
        if inner.read(content) {
            inner.give_back();
            inner.held = buffer;
            fresh = true;
        } else {
            // SAFETY: the buffer was just taken from this stream.
            unsafe { (inner.library.stream_queue_buffer)(inner.stream, buffer) };
        }
    }
    if fresh {
        let size = (inner.part.width, inner.part.height);
        inner.shown.change(|seen| {
            seen.pictures += 1;
            seen.size = size;
        });
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::*;

    #[test]
    fn the_layouts_are_those_of_the_library() {
        assert_eq!(size_of::<Events>(), 96);
        assert_eq!(offset_of!(Events, param_changed), 40);
        assert_eq!(offset_of!(Events, process), 64);
        assert_eq!(size_of::<Buffer>(), 40);
        assert_eq!(size_of::<Content>(), 24);
        assert_eq!(size_of::<Data>(), 40);
        assert_eq!(offset_of!(Data, chunk), 32);
        assert_eq!(size_of::<Meta>(), 16);
        assert_eq!(size_of::<Chunk>(), 16);
    }

    #[test]
    fn pods_start_where_numbers_may_and_keep_their_bytes() {
        let pods = aligned([pod::offer(true)]);
        let bytes: Vec<u8> = pods[0].iter().flat_map(|word| word.to_ne_bytes()).collect();
        assert_eq!(bytes, pod::offer(true));
    }
}
