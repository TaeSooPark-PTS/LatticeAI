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
#[cfg(all(unix, not(target_os = "macos")))]
const END_LIMIT: Duration = Duration::from_millis(500);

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

/// Runs the guard on the ledger behind standard input.
#[cfg(unix)]
pub fn run() -> HarnessResult<()> {
    use std::os::fd::AsFd;
    let input = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|error| HarnessError::internal(format!("open the input ledger: {error}")))?;
    let ledger = SharedLedger::map(&std::fs::File::from(input))?;
    let boot = clock::boot_id().ok_or_else(|| HarnessError::unsupported("the boot identity"))?;
    if !ledger.belongs_to(boot) {
        return Err(HarnessError::invalid(
            "the input ledger is not from this boot",
        ));
    }
    let (pid, started) = ledger.worker();
    let mut worker = exit::ProcessExit::open(pid, started)?;
    let mut platform = hands::Hands::new()?;
    stand_guard(&ledger, &mut platform, &mut worker, &|| {
        clock::boot_ms().unwrap_or_default()
    });
    Ok(())
}

#[cfg(not(unix))]
pub fn run() -> HarnessResult<()> {
    Err(HarnessError::unsupported(
        "the input guard on this platform",
    ))
}

#[cfg(target_os = "macos")]
use lattice_desktop_macos::guard as hands;

#[cfg(all(unix, not(target_os = "macos")))]
mod hands {
    use super::*;
    use lattice_control_core::held::HeldInput;

    /// Ends the worker. Nothing can be pressed on this platform, so a held
    /// input is reported as stuck instead of being called released.
    pub struct Hands;

    impl Hands {
        pub fn new() -> HarnessResult<Self> {
            Ok(Self)
        }
    }

    impl GuardPlatform for Hands {
        fn end_worker(&mut self, pid: u32, start: u64) -> bool {
            clock::end_process(pid, start, END_LIMIT)
        }

        fn is_down(&mut self, _input: &HeldInput) -> bool {
            true
        }

        fn is_physically_down(&mut self, _input: &HeldInput) -> bool {
            false
        }

        fn press_escape(&mut self) -> bool {
            false
        }

        fn drag_cancelled(&mut self, _input: &HeldInput) -> bool {
            false
        }

        fn release(&mut self, _input: &HeldInput) -> bool {
            false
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
            ledger,
            file,
            child: Mutex::new(None),
        })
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
            .env_clear()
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
