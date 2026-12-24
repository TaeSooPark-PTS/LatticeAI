//! The process that lets go of held buttons and keys when this one cannot.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use lattice_control_core::held::{recover, GuardPlatform, HeldInputLedger, HEARTBEAT_MS};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_sys::clock;

use super::ledger::SharedLedger;
use super::session::InputGuard;

const START_LIMIT: Duration = Duration::from_secs(2);

/// Reports the end of one process.
pub trait ExitWatch {
    /// Waits up to `limit` and returns whether the process is gone.
    fn ended_within(&mut self, limit: Duration) -> bool;
}

/// Watches the worker until it ends and lets go of what it leaves behind.
///
/// The worker is ended as well when it holds something and stops answering.
pub fn stand_guard(
    ledger: &HeldInputLedger,
    platform: &mut dyn GuardPlatform,
    worker: &mut dyn ExitWatch,
    now_ms: &dyn Fn() -> u64,
) {
    loop {
        ledger.beat_guard(now_ms());
        let ended = worker.ended_within(Duration::from_millis(HEARTBEAT_MS / 2));
        if ledger.needs_recovery(!ended, now_ms()) {
            let _outcomes = recover(ledger, platform);
        }
        if ended {
            return;
        }
    }
}

/// Tells the guard that the desktop lets go of what an ended program held.
pub const LETS_GO: &str = "--lets-go";

/// The ledger behind standard input.
fn handed_over() -> HarnessResult<std::fs::File> {
    #[cfg(unix)]
    let input = {
        use std::os::fd::AsFd;
        std::io::stdin().as_fd().try_clone_to_owned()
    };
    #[cfg(windows)]
    let input = {
        use std::os::windows::io::AsHandle;
        std::io::stdin().as_handle().try_clone_to_owned()
    };
    input
        .map(std::fs::File::from)
        .map_err(|error| HarnessError::internal(format!("open the input ledger: {error}")))
}

/// Runs the guard on the ledger behind standard input.
pub fn run() -> HarnessResult<()> {
    let ledger = SharedLedger::map(&handed_over()?)?;
    let boot = clock::boot_id().ok_or_else(|| HarnessError::unsupported("the boot identity"))?;
    if !ledger.belongs_to(boot) {
        return Err(HarnessError::invalid(
            "the input ledger is not from this boot",
        ));
    }
    let (pid, started) = ledger.worker();
    let mut worker = exit::ProcessExit::open(pid, started)?;
    let mut platform = hands()?;
    stand_guard(&ledger, platform.as_mut(), &mut worker, &|| {
        clock::boot_ms().unwrap_or_default()
    });
    Ok(())
}

#[cfg(target_os = "macos")]
fn hands() -> HarnessResult<Box<dyn GuardPlatform>> {
    Ok(Box::new(lattice_desktop_macos::guard::Hands::new()?))
}

#[cfg(windows)]
fn hands() -> HarnessResult<Box<dyn GuardPlatform>> {
    Ok(Box::new(lattice_desktop_windows::guard::Hands::new()?))
}

/// Without a desktop to press anything on, the worker is ended and what it
/// held is reported as stuck.
#[cfg(target_os = "linux")]
fn hands() -> HarnessResult<Box<dyn GuardPlatform>> {
    use lattice_desktop_linux::{wayland, x11};
    if std::env::args().any(|argument| argument == LETS_GO) {
        return Ok(Box::new(wayland::guard::Hands::with(true)));
    }
    Ok(match x11::guard::Hands::new() {
        Ok(hands) => Box::new(hands),
        Err(_) => Box::new(wayland::guard::Hands::with(false)),
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn hands() -> HarnessResult<Box<dyn GuardPlatform>> {
    Err(HarnessError::unsupported(
        "the input guard on this platform",
    ))
}

#[cfg(windows)]
pub(crate) mod exit {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    use super::*;

    /// Learns of the end of a process from the kernel.
    pub struct ProcessExit {
        handle: OwnedHandle,
    }

    impl ProcessExit {
        pub fn open(pid: u32, started: u64) -> HarnessResult<Self> {
            // SAFETY: the call takes plain values and returns a handle or null.
            let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
            if raw.is_null() {
                return Err(HarnessError::not_found("the process to guard"));
            }
            // SAFETY: the system just returned this handle and nothing else owns it.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
            (clock::process_started(pid) == Some(started))
                .then_some(Self { handle })
                .ok_or_else(|| HarnessError::not_found("the process to guard"))
        }
    }

    impl ExitWatch for ProcessExit {
        fn ended_within(&mut self, limit: Duration) -> bool {
            let limit = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
            // SAFETY: the handle is open with the right to wait for it.
            (unsafe { WaitForSingleObject(self.handle.as_raw_handle(), limit) }) != WAIT_TIMEOUT
        }
    }
}

#[cfg(unix)]
pub(crate) mod exit {
    use super::*;

    fn watched(pid: u32, started: u64) -> HarnessResult<libc::pid_t> {
        libc::pid_t::try_from(pid)
            .ok()
            .filter(|pid| *pid > 1 && clock::process_started(*pid as u32) == Some(started))
            .ok_or_else(|| HarnessError::not_found("the process to guard"))
    }

    /// Learns of the end of a process from the kernel.
    pub struct ProcessExit {
        handle: std::os::fd::OwnedFd,
    }

    #[cfg(target_os = "linux")]
    impl ProcessExit {
        pub fn open(pid: u32, started: u64) -> HarnessResult<Self> {
            use std::os::fd::FromRawFd;
            let raw = watched(pid, started)?;
            // SAFETY: pidfd_open takes a process number and flags and returns a descriptor or -1.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw, 0) };
            let fd = i32::try_from(fd)
                .ok()
                .filter(|fd| *fd >= 0)
                .ok_or_else(|| {
                    HarnessError::unsupported(format!(
                        "process watching: {}",
                        std::io::Error::last_os_error()
                    ))
                })?;
            // SAFETY: the kernel just returned this descriptor and nothing else owns it.
            let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
            watched(pid, started)?;
            Ok(Self { handle })
        }
    }

    #[cfg(target_os = "linux")]
    impl ExitWatch for ProcessExit {
        fn ended_within(&mut self, limit: Duration) -> bool {
            use std::os::fd::AsRawFd;
            let mut waiting = libc::pollfd {
                fd: self.handle.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let limit = i32::try_from(limit.as_millis()).unwrap_or(i32::MAX);
            // SAFETY: `waiting` is one valid entry and lives through the call.
            (unsafe { libc::poll(&raw mut waiting, 1, limit) }) > 0
        }
    }

    #[cfg(not(target_os = "linux"))]
    impl ProcessExit {
        pub fn open(pid: u32, started: u64) -> HarnessResult<Self> {
            use std::os::fd::{AsRawFd, FromRawFd};
            let raw = watched(pid, started)?;
            // SAFETY: kqueue takes no arguments and returns a descriptor or -1.
            let queue = unsafe { libc::kqueue() };
            if queue < 0 {
                return Err(HarnessError::unsupported("process watching"));
            }
            // SAFETY: the kernel just returned this descriptor and nothing else owns it.
            let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(queue) };
            let change = libc::kevent {
                ident: raw as usize,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_ADD,
                fflags: libc::NOTE_EXIT,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            // SAFETY: one valid change is passed, no events are read, and no timeout is needed for that.
            let added = unsafe {
                libc::kevent(
                    handle.as_raw_fd(),
                    &raw const change,
                    1,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            };
            if added < 0 {
                return Err(HarnessError::not_found("the process to guard"));
            }
            watched(pid, started)?;
            Ok(Self { handle })
        }
    }

    #[cfg(not(target_os = "linux"))]
    impl ExitWatch for ProcessExit {
        fn ended_within(&mut self, limit: Duration) -> bool {
            use std::os::fd::AsRawFd;
            let limit = libc::timespec {
                tv_sec: limit.as_secs() as libc::time_t,
                tv_nsec: libc::c_long::from(limit.subsec_nanos() as i32),
            };
            let mut event = std::mem::MaybeUninit::<libc::kevent>::uninit();
            // SAFETY: the queue is open, `event` has room for one entry and `limit` lives through the call.
            (unsafe {
                libc::kevent(
                    self.handle.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    event.as_mut_ptr(),
                    1,
                    &raw const limit,
                )
            }) > 0
        }
    }
}

/// Starts the guard program while a lease is active.
pub struct GuardProcess {
    program: PathBuf,
    arguments: &'static [&'static str],
    ledger: SharedLedger,
    file: std::fs::File,
    child: Mutex<Option<Child>>,
}

impl GuardProcess {
    /// Prepares the ledger for this process and `program` to share.
    pub fn new(program: PathBuf) -> HarnessResult<Self> {
        let (ledger, file) = SharedLedger::create()?;
        let own = std::process::id();
        let (Some(boot), Some(started)) = (clock::boot_id(), clock::process_started(own)) else {
            return Err(HarnessError::unsupported("the identity of this process"));
        };
        ledger.open_session(boot, own, started);
        Ok(Self {
            program,
            arguments: &[],
            ledger,
            file,
            child: Mutex::new(None),
        })
    }

    /// Tells the guard what it needs to know about the desktop.
    pub fn with_arguments(mut self, arguments: &'static [&'static str]) -> Self {
        self.arguments = arguments;
        self
    }

    fn end(child: &mut Option<Child>) {
        if let Some(mut old) = child.take() {
            let _gone = old.kill();
            let _reaped = old.wait();
        }
    }
}

impl InputGuard for GuardProcess {
    fn ledger(&self) -> &HeldInputLedger {
        &self.ledger
    }

    fn ensure(&self) -> HarnessResult<()> {
        let alive = || {
            self.ledger
                .guard_alive(clock::boot_ms().unwrap_or(u64::MAX))
        };
        if alive() {
            return Ok(());
        }
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if alive() {
            return Ok(());
        }
        Self::end(&mut child);
        let file = self
            .file
            .try_clone()
            .map_err(|error| HarnessError::internal(format!("share the ledger: {error}")))?;
        let started = Command::new(&self.program)
            .stdin(Stdio::from(file))
            .stdout(Stdio::null())
            .args(self.arguments)
            .env_clear()
            .envs(super::told(super::SESSION_VARIABLES.iter().copied()))
            .spawn()
            .map_err(|error| match error.kind() {
                ErrorKind::NotFound => HarnessError::unsupported("input without its guard program"),
                _ => HarnessError::internal(format!("start the input guard: {error}")),
            })?;
        *child = Some(started);
        let limit = Instant::now() + START_LIMIT;
        while !alive() {
            if Instant::now() >= limit {
                Self::end(&mut child);
                return Err(HarnessError::internal("the input guard did not answer"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    fn rest(&self) {
        if self.ledger.held().is_empty() {
            Self::end(&mut self.child.lock().unwrap_or_else(PoisonError::into_inner));
        }
    }
}

impl Drop for GuardProcess {
    fn drop(&mut self) {
        self.rest();
    }
}
