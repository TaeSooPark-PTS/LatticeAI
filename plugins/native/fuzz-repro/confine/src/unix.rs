//! What Linux and macOS share: limits of the kernel, waiting and stopping.

use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::platform::Process;
use crate::{Ending, Limits, Spec, Stop};

/// How the first program of a run ended, and what the run used in all.
pub(crate) struct Last {
    pub ending: Ending,
    pub stop: Option<Stop>,
    pub cpu_ms: u64,
    pub memory_kib: u64,
}

/// A command with the environment, folder and streams of `spec`, in a process group of its own.
pub(crate) fn command(spec: &Spec, program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .args(&spec.args)
        .env_clear()
        .envs(spec.env.iter().map(|(key, value)| (key, value)))
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    command
}

/// Limits that the kernel enforces for each process.
#[derive(Clone, Copy)]
pub(crate) struct Rlimits {
    cpu_s: u64,
    address_space: Option<u64>,
    file_size: u64,
    tasks: Option<u64>,
}

const OPEN_FILES: u64 = 256;
/// Address space that programs reserve for code and libraries without using it.
const ADDRESS_SLACK: u64 = 512 * 1024 * 1024;

impl Rlimits {
    pub fn new(limits: &Limits, sparse_memory: bool, tasks_of_user: impl Fn() -> u64) -> Self {
        Self {
            cpu_s: limits.cpu_ms.div_ceil(1000).max(1),
            address_space: (!sparse_memory)
                .then(|| limits.memory_mib.saturating_mul(1024 * 1024) + ADDRESS_SLACK),
            file_size: limits.disk_mib.saturating_mul(1024 * 1024),
            tasks: (user() != 0).then(|| tasks_of_user() + u64::from(limits.processes) * 8 + 256),
        }
    }

    /// Applies the limits to the calling process. Only makes system calls.
    pub fn enter(&self) -> io::Result<()> {
        limit(libc::RLIMIT_CPU, self.cpu_s, self.cpu_s + 1)?;
        limit(libc::RLIMIT_FSIZE, self.file_size, self.file_size)?;
        limit(libc::RLIMIT_CORE, 0, 0)?;
        limit(libc::RLIMIT_NOFILE, OPEN_FILES, OPEN_FILES)?;
        if let Some(tasks) = self.tasks {
            limit(libc::RLIMIT_NPROC, tasks, tasks)?;
        }
        if let Some(bytes) = self.address_space {
            limit(libc::RLIMIT_AS, bytes, bytes)?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
type Resource = libc::__rlimit_resource_t;
#[cfg(not(target_os = "linux"))]
type Resource = libc::c_int;

/// Sets a limit, or keeps a lower one that is already in place.
fn limit(resource: Resource, soft: u64, hard: u64) -> io::Result<()> {
    let mut now = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `now` is a plain structure that the call fills.
    if unsafe { libc::getrlimit(resource, &mut now) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let hard = now.rlim_max.min(hard);
    let new = libc::rlimit {
        rlim_cur: hard.min(soft),
        rlim_max: hard,
    };
    // SAFETY: `new` lives through the call.
    if unsafe { libc::setrlimit(resource, &new) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn user() -> u32 {
    // SAFETY: getuid has no arguments and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(target_os = "linux")]
mod linux_only {
    use std::io;

    const PRIORITY_STEP: libc::c_int = 10;

    pub(crate) fn setting(name: libc::c_int, fallback: u64) -> u64 {
        // SAFETY: sysconf takes a number and touches no memory of ours.
        u64::try_from(unsafe { libc::sysconf(name) })
            .ok()
            .filter(|value| *value > 0)
            .unwrap_or(fallback)
    }

    fn prctl(option: libc::c_int, value: libc::c_ulong) -> io::Result<()> {
        const NONE: libc::c_ulong = 0;
        // SAFETY: the options used here take numbers, not pointers.
        if unsafe { libc::prctl(option, value, NONE, NONE, NONE) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(crate) fn forbid_new_privileges() -> io::Result<()> {
        prctl(libc::PR_SET_NO_NEW_PRIVS, 1)
    }

    pub(crate) fn die_with_parent() -> io::Result<()> {
        prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong)
    }

    /// Makes this process the parent of whatever a debugger leaves behind, so it can be stopped.
    pub(crate) fn adopt_orphans() {
        drop(prctl(libc::PR_SET_CHILD_SUBREAPER, 1));
    }

    /// Gives up what root may do. An ordinary user has nothing to give up, so failing is fine.
    /// What `be_counted` hands on stays.
    pub(crate) fn drop_capabilities(counted: bool) {
        let spared = if counted { u64::from(FILES) } else { 0 };
        for capability in (0..64).filter(|bit| spared & (1 << bit) == 0) {
            drop(prctl(libc::PR_CAPBSET_DROP, capability));
        }
    }

    /// Lets the watcher run before the program, however many copies of itself the program starts.
    pub(crate) fn step_back() {
        // SAFETY: nice takes a number; a refusal only leaves the priority as it was.
        unsafe {
            libc::nice(PRIORITY_STEP);
        }
    }

    /// Opening files of any owner, which the sandbox then allows only where it was told to.
    const FILES: u32 = 0b0110;
    const CAPABILITIES_VERSION: u32 = 0x2008_0522;

    #[repr(C)]
    struct CapabilityHeader {
        version: u32,
        pid: libc::c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CapabilityData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    /// Keeps only the right to open files, and hands it on to the program that starts next.
    fn keep_only_files() -> io::Result<()> {
        let header = CapabilityHeader {
            version: CAPABILITIES_VERSION,
            pid: 0,
        };
        let low = CapabilityData {
            effective: FILES,
            permitted: FILES,
            inheritable: FILES,
        };
        let data = [low, CapabilityData::default()];
        // SAFETY: both structures have the shape of this version and live through the call.
        if unsafe { libc::syscall(libc::SYS_capset, &header, data.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for capability in (0..32).filter(|bit| FILES & (1 << bit) != 0) {
            // SAFETY: this option takes numbers, not pointers.
            let answer = unsafe {
                libc::prctl(
                    libc::PR_CAP_AMBIENT,
                    libc::PR_CAP_AMBIENT_RAISE as libc::c_ulong,
                    capability as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                )
            };
            if answer != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// The kernel never limits how many tasks root starts, so root becomes a user of its own for
    /// each run. An ordinary user stays who it is.
    pub(crate) fn be_counted(tasks: u64) -> io::Result<()> {
        const FIRST_USER: libc::uid_t = 1_900_000_000;
        if super::user() != 0 {
            return Ok(());
        }
        prctl(libc::PR_SET_KEEPCAPS, 1)?;
        // SAFETY: both calls take and give numbers, and a forked child has no other threads.
        let answer = unsafe {
            let user = FIRST_USER + libc::getpid().unsigned_abs();
            libc::syscall(libc::SYS_setresuid, user, user, user)
        };
        if answer != 0 {
            return Err(io::Error::last_os_error());
        }
        keep_only_files()?;
        super::limit(libc::RLIMIT_NPROC, tasks, tasks)
    }

    /// Loads the program at the same addresses each time, so that a crash repeats exactly.
    pub(crate) fn same_addresses_every_time() {
        // SAFETY: personality takes a number; a refusal only means addresses vary.
        unsafe {
            libc::personality(libc::ADDR_NO_RANDOMIZE as libc::c_ulong);
        }
    }
}
#[cfg(target_os = "linux")]
pub(crate) use linux_only::*;

impl Process {
    pub fn id(&self) -> u32 {
        self.pid().unsigned_abs()
    }

    pub fn members(&self) -> Vec<u32> {
        self.run_members()
            .into_iter()
            .map(i32::unsigned_abs)
            .collect()
    }

    /// Stops the whole run at once. Signalling the group is atomic, so a program that keeps
    /// starting copies of itself cannot outrun it.
    pub fn kill(&self) {
        // SAFETY: the first process is not collected yet, so its number still belongs to this run.
        unsafe {
            libc::kill(-self.pid(), libc::SIGKILL);
        }
        for _ in 0..MAX_ROUNDS {
            let left: Vec<i32> = self
                .run_members()
                .into_iter()
                .filter(|pid| *pid != self.pid() && !is_dead(*pid))
                .collect();
            if left.is_empty() {
                return;
            }
            for pid in left {
                // SAFETY: the process was found a moment ago below the first one of this run.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    pub fn has_ended(&self) -> bool {
        ended(self.pid(), libc::WNOHANG)
    }

    /// Waits up to `time` for the first program to end.
    pub fn wait_for(&self, time: Duration) -> bool {
        let start = Instant::now();
        let mut nap = Duration::from_micros(50);
        while !self.has_ended() {
            if start.elapsed() >= time {
                return false;
            }
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(2));
        }
        true
    }

    /// Waits for the first program, stops what it left running, and collects them.
    pub fn wait_and_clear(&self) -> io::Result<Last> {
        while !ended(self.pid(), 0) {
            if io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                return Err(io::Error::from_raw_os_error(libc::ECHILD));
            }
        }
        let others: Vec<i32> = self
            .run_members()
            .into_iter()
            .filter(|pid| *pid != self.pid())
            .collect();
        self.kill();
        let mut status = 0;
        // SAFETY: rusage is a plain structure for which zero is valid.
        let mut used: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers lead to live values, and the number is our own child's.
        let answer = unsafe { libc::wait4(self.pid(), &mut status, 0, &mut used) };
        if answer < 0 {
            return Err(io::Error::last_os_error());
        }
        for pid in others {
            // SAFETY: a null status is allowed. Processes that are not our children are refused.
            unsafe {
                libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG);
            }
        }
        let ending = if libc::WIFSIGNALED(status) {
            Ending::Signal(libc::WTERMSIG(status))
        } else {
            Ending::Exit(libc::WEXITSTATUS(status))
        };
        let stop = match ending {
            Ending::Signal(libc::SIGXCPU) => Some(Stop::Cpu),
            Ending::Signal(libc::SIGXFSZ) => Some(Stop::Disk),
            _ => None,
        };
        Ok(Last {
            ending,
            stop,
            cpu_ms: time_ms(used.ru_utime) + time_ms(used.ru_stime),
            memory_kib: resident_kib(used.ru_maxrss),
        })
    }
}

/// Rounds of looking for processes that left the group. Each round leaves only newer ones.
const MAX_ROUNDS: u32 = 50;

fn is_dead(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    let missing = unsafe { libc::kill(pid, 0) } != 0;
    missing || ended(pid, libc::WNOHANG)
}

/// Whether a child has ended, without collecting it.
fn ended(pid: i32, wait: libc::c_int) -> bool {
    // SAFETY: siginfo is a plain structure for which zero is valid.
    let mut found: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: `found` lives through the call.
    let answer = unsafe {
        libc::waitid(
            libc::P_PID,
            pid.unsigned_abs(),
            &mut found,
            libc::WEXITED | libc::WNOWAIT | wait,
        )
    };
    answer == 0 && found.si_signo == libc::SIGCHLD
}

fn time_ms(time: libc::timeval) -> u64 {
    let seconds = u64::try_from(time.tv_sec).unwrap_or(0);
    let micros = u64::try_from(time.tv_usec).unwrap_or(0);
    seconds * 1000 + micros / 1000
}

fn resident_kib(value: libc::c_long) -> u64 {
    let value = u64::try_from(value).unwrap_or(0);
    if cfg!(target_os = "macos") {
        value / 1024
    } else {
        value
    }
}
