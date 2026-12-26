//! Runs a program that nobody trusts: a crashing test program, a fuzzer, a notebook cell or a
//! debugger with the program it debugs.
//!
//! The child sees only the folders it is given, has no network, and is stopped when it uses more
//! processor time, memory, processes, disk or output than allowed. When this computer cannot
//! enforce that, [`spawn`] and [`run`] fail and nothing starts. There is no other way to start a
//! program in this crate.
//!
//! The sandbox works inside the one that the application puts around a pack, so it needs no
//! privileges and no other program.

mod run;
mod usage;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(unix)]
mod unix;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("no sandbox is known for this system");

use std::ffi::OsString;
use std::path::PathBuf;

pub use run::{run, run_with, spawn, Running};

/// Most that one run may use. Every field is a hard limit for the program and its children together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub cpu_ms: u64,
    pub wall_ms: u64,
    pub memory_mib: u64,
    pub processes: u32,
    /// Size of everything in the writable folders.
    pub disk_mib: u64,
    /// Standard output and standard error, each.
    pub output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cpu_ms: 10_000,
            wall_ms: 20_000,
            memory_mib: 1_024,
            processes: 16,
            disk_mib: 256,
            output_bytes: 1024 * 1024,
        }
    }
}

/// What the program may do beyond an ordinary one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Purpose {
    #[default]
    Program,
    /// A debugger: it may trace the programs it starts.
    Debugger,
    /// A debugger that looks into a program that already runs. The system forbids that from inside
    /// a folder sandbox, so such a debugger keeps only the limits, the ban on the network and the
    /// ban on new privileges. Use it only for a debugger that the system installed.
    Attach,
}

/// A program to run and everything it can reach.
#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    /// The whole environment. Nothing is inherited.
    pub env: Vec<(OsString, OsString)>,
    pub stdin: Vec<u8>,
    /// Folders and files it may read and run, besides the system's own.
    pub read: Vec<PathBuf>,
    /// Folders it may change.
    pub write: Vec<PathBuf>,
    pub limits: Limits,
    pub purpose: Purpose,
    /// The program reserves far more address space than it uses, as sanitizers and some runtimes do.
    /// The memory limit then counts only what is in use.
    pub sparse_memory: bool,
}

/// How the program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Ended by itself with this code.
    Exit(i32),
    /// Ended by a signal.
    Signal(i32),
}

/// The limit that stopped the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Cpu,
    Wall,
    Memory,
    Processes,
    Disk,
    Output,
    /// The caller no longer wanted the result.
    Cancelled,
}

impl Stop {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Wall => "wall",
            Self::Memory => "memory",
            Self::Processes => "processes",
            Self::Disk => "disk",
            Self::Output => "output",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Result of a run.
#[derive(Debug, Clone)]
pub struct Finished {
    pub ending: Ending,
    pub stop: Option<Stop>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub wall_ms: u64,
    pub cpu_ms: u64,
    pub peak_memory_kib: u64,
}

impl Finished {
    /// Ended by itself with code 0.
    pub fn succeeded(&self) -> bool {
        self.stop.is_none() && self.ending == Ending::Exit(0)
    }
}

/// How the sandbox is enforced on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shield {
    /// `landlock+seccomp`, `seatbelt` or `appcontainer+job`.
    pub kind: &'static str,
    /// True when the surrounding sandbox of the application is what confines the child.
    pub inherited: bool,
    /// True when a child cannot signal programs outside its sandbox, debuggers included.
    pub signals: bool,
}

#[derive(Debug)]
pub enum ConfineError {
    /// This computer cannot enforce the sandbox, so nothing was started.
    Unavailable(String),
    /// The program could not be started inside the sandbox.
    Start(std::io::Error),
    Io(std::io::Error),
}

impl std::fmt::Display for ConfineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "no sandbox is available: {reason}"),
            Self::Start(error) => write!(f, "cannot start the program: {error}"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ConfineError {}

pub type ConfineResult<T> = Result<T, ConfineError>;

/// Tells how children are confined here, or why they cannot be.
pub fn shield() -> ConfineResult<Shield> {
    platform::shield()
}

/// Takes the network and the right to start programs away from this process, for good.
///
/// For packs that only read files. Answers false where the system has no such switch.
pub fn seal_self() -> ConfineResult<bool> {
    platform::seal_self()
}

/// Asks a program to stand still under its debugger, as Ctrl+C does. A program that no debugger
/// holds would end, so ask only for one that is held.
#[cfg(unix)]
pub fn interrupt(pid: u32) -> std::io::Result<()> {
    let pid = i32::try_from(pid).map_err(std::io::Error::other)?;
    if pid <= 1 {
        return Err(std::io::Error::other("not a program"));
    }
    // SAFETY: kill takes two numbers, and the number of the program is above one.
    match unsafe { libc::kill(pid, libc::SIGINT) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Looks for a program in the folders where systems and package managers install them. `PATH` is
/// not used, because anyone can change it.
pub fn find_program(names: &[&str]) -> Option<PathBuf> {
    let folders = platform::program_folders();
    names.iter().find_map(|name| {
        folders
            .iter()
            .map(|folder| folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
            .find(|path| path.is_file())
    })
}
