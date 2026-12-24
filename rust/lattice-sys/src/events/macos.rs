use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};

use super::SystemChange;

const POWER_NAMES: [&CStr; 3] = [
    c"com.apple.system.powersources.source",
    c"com.apple.system.thermalpressurelevel",
    c"com.apple.system.lowpowermode",
];
const NOTIFY_STATUS_OK: u32 = 0;
const NOTIFY_REUSE: c_int = 1;
const PRESSURE_NORMAL: usize = 1;
const PRESSURE_WARN: usize = 2;
const PRESSURE_CRITICAL: usize = 4;
const QOS_CLASS_UTILITY: isize = 0x11;

#[repr(C)]
struct DispatchSourceType {
    _opaque: [u8; 0],
}

extern "C" {
    static _dispatch_source_type_memorypressure: DispatchSourceType;

    fn notify_register_file_descriptor(
        name: *const c_char,
        descriptor: *mut c_int,
        flags: c_int,
        token: *mut c_int,
    ) -> u32;
    fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
    fn dispatch_source_create(
        kind: *const DispatchSourceType,
        handle: usize,
        mask: usize,
        queue: *mut c_void,
    ) -> *mut c_void;
    fn dispatch_set_context(object: *mut c_void, context: *mut c_void);
    fn dispatch_source_set_event_handler_f(
        source: *mut c_void,
        handler: extern "C" fn(*mut c_void),
    );
    fn dispatch_resume(object: *mut c_void);
}

/// Lives as long as the process, because notifications arrive until it ends.
pub(super) struct Source {
    power: Option<File>,
    memory: Option<File>,
}

impl Source {
    pub(super) fn open() -> Option<Self> {
        let source = Self {
            power: power_notifications(),
            memory: memory_notifications(),
        };
        (source.power.is_some() || source.memory.is_some()).then_some(source)
    }

    pub(super) fn wait(&mut self) -> Option<SystemChange> {
        let mut watched = [entry(self.power.as_ref()), entry(self.memory.as_ref())];
        // SAFETY: `watched` is a live array of two initialised `pollfd` and its length is passed; entries with fd -1 are skipped.
        let ready = unsafe { libc::poll(watched.as_mut_ptr(), 2, -1) };
        if ready < 0 {
            let interrupted =
                std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
            return interrupted.then(SystemChange::default);
        }
        let change = SystemChange {
            power: watched[0].revents != 0 && consume(&mut self.power),
            memory: watched[1].revents != 0 && consume(&mut self.memory),
        };
        (self.power.is_some() || self.memory.is_some()).then_some(change)
    }
}

fn entry(file: Option<&File>) -> libc::pollfd {
    libc::pollfd {
        fd: file.map_or(-1, AsRawFd::as_raw_fd),
        events: libc::POLLIN,
        revents: 0,
    }
}

fn consume(slot: &mut Option<File>) -> bool {
    let mut buffer = [0u8; 64];
    let read = slot
        .as_mut()
        .and_then(|file| file.read(&mut buffer).ok())
        .unwrap_or(0);
    if read == 0 {
        *slot = None;
    }
    read > 0
}

fn power_notifications() -> Option<File> {
    let mut descriptor: RawFd = -1;
    for name in POWER_NAMES {
        let mut token = 0;
        let mut candidate = descriptor;
        let flags = if descriptor < 0 { 0 } else { NOTIFY_REUSE };
        // SAFETY: `name` is NUL-terminated and both out-pointers name live integers; with NOTIFY_REUSE the descriptor is the one from an earlier call.
        let status = unsafe {
            notify_register_file_descriptor(name.as_ptr(), &mut candidate, flags, &mut token)
        };
        if status == NOTIFY_STATUS_OK {
            descriptor = candidate;
        }
    }
    // SAFETY: a successful registration returned `descriptor`, and only this value reads and closes it.
    (descriptor >= 0).then(|| unsafe { File::from_raw_fd(descriptor) })
}

/// The descriptor that the handler writes to travels as the context pointer itself.
extern "C" fn pressure_changed(context: *mut c_void) {
    let Ok(descriptor) = RawFd::try_from(context.addr()) else {
        return;
    };
    let byte = [1u8];
    // SAFETY: `byte` is one readable byte and the pipe end stays open for the life of the process.
    unsafe { libc::write(descriptor, byte.as_ptr().cast(), 1) };
}

fn memory_notifications() -> Option<File> {
    let mut ends: [c_int; 2] = [-1; 2];
    // SAFETY: `ends` has room for the two descriptors that `pipe` stores.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: the read end was just created and only this value owns it.
    let reader = unsafe { File::from_raw_fd(ends[0]) };
    for end in ends {
        // SAFETY: `end` is a live descriptor and the flags are plain integers.
        unsafe { libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // SAFETY: the write end is live; a full pipe then drops the byte instead of blocking the queue.
    unsafe { libc::fcntl(ends[1], libc::F_SETFL, libc::O_NONBLOCK) };
    let context = usize::try_from(ends[1]).ok()?;
    let mask = PRESSURE_NORMAL | PRESSURE_WARN | PRESSURE_CRITICAL;
    // SAFETY: the source type is the constant exported by libdispatch, the queue is a global queue that always exists, and the created source is checked before use and never released.
    unsafe {
        let source = dispatch_source_create(
            &raw const _dispatch_source_type_memorypressure,
            0,
            mask,
            dispatch_get_global_queue(QOS_CLASS_UTILITY, 0),
        );
        if source.is_null() {
            libc::close(ends[1]);
            return None;
        }
        dispatch_set_context(source, std::ptr::without_provenance_mut(context));
        dispatch_source_set_event_handler_f(source, pressure_changed);
        dispatch_resume(source);
    }
    Some(reader)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_notifications_can_be_subscribed() {
        let source = Source::open().expect("subscription");
        assert!(source.power.is_some());
        assert!(source.memory.is_some());
    }
}
