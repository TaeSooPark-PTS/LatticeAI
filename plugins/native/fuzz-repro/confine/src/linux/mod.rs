//! The Linux sandbox: Landlock for folders, a system call filter for everything else, and limits
//! that the kernel and a watcher enforce together.

mod landlock;
mod proc;
mod seccomp;

use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;

use landlock::{Access, Ruleset};

use crate::unix::{self, Rlimits};
use crate::usage::Usage;
use crate::{ConfineError, ConfineResult, Purpose, Shield, Spec};

/// What every program may read: the system itself, without anyone's settings or data.
const SYSTEM: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/nix/store",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/alternatives",
    "/etc/localtime",
    "/etc/ssl/openssl.cnf",
    "/etc/timezone",
    "/etc/locale.alias",
    "/etc/nsswitch.conf",
    "/etc/debian_version",
    "/etc/os-release",
    "/proc/cpuinfo",
    "/proc/meminfo",
    "/proc/filesystems",
    "/proc/version",
    "/proc/sys",
    "/sys/devices/system/cpu",
];

const DEVICES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/full",
    "/dev/random",
    "/dev/urandom",
];

/// What a debugger needs beyond that: the processes it starts, and a terminal for them.
const FOR_DEBUGGERS: &[(&str, Access)] = &[
    ("/proc", Access::Read),
    ("/etc/gdb", Access::Read),
    ("/dev/ptmx", Access::Device),
    ("/dev/pts", Access::Device),
];

pub(crate) fn program_folders() -> Vec<PathBuf> {
    [
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/lib/llvm-21/bin",
        "/usr/lib/llvm-20/bin",
        "/usr/lib/llvm-19/bin",
        "/usr/lib/llvm-18/bin",
        "/usr/lib/llvm-17/bin",
        "/usr/local/go/bin",
        "/home/linuxbrew/.linuxbrew/bin",
        "/run/current-system/sw/bin",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn landlock_version() -> ConfineResult<u32> {
    landlock::version().map_err(|error| {
        ConfineError::Unavailable(format!(
            "this Linux kernel has no Landlock, which needs version 5.13 or newer ({error})"
        ))
    })
}

pub(crate) fn shield() -> ConfineResult<Shield> {
    let version = landlock_version()?;
    Ok(Shield {
        kind: "landlock+seccomp",
        inherited: false,
        signals: version >= 6,
    })
}

pub(crate) fn seal_self() -> ConfineResult<bool> {
    unix::forbid_new_privileges().map_err(ConfineError::Io)?;
    seccomp::build_seal()
        .enter(true)
        .map(|()| true)
        .map_err(ConfineError::Io)
}

fn ruleset(spec: &Spec, version: u32) -> io::Result<Ruleset> {
    let ruleset = Ruleset::new(version)?;
    for path in SYSTEM {
        ruleset.allow(Path::new(path), Access::Read)?;
    }
    for path in DEVICES {
        ruleset.allow(Path::new(path), Access::Device)?;
    }
    if spec.purpose == Purpose::Debugger {
        for (path, access) in FOR_DEBUGGERS {
            ruleset.allow(Path::new(path), *access)?;
        }
    }
    ruleset.allow(&spec.program, Access::Read)?;
    for path in &spec.read {
        ruleset.allow(path, Access::Read)?;
    }
    for path in &spec.write {
        ruleset.allow(path, Access::Write)?;
    }
    Ok(ruleset)
}

/// One confined program and everything it starts.
pub(crate) struct Process {
    pid: i32,
    ticks_per_second: u64,
    page_kib: u64,
}

impl Process {
    pub fn start(spec: &Spec) -> ConfineResult<(Self, Child)> {
        let version = landlock_version()?;
        let folders = match spec.purpose {
            Purpose::Attach => None,
            Purpose::Program | Purpose::Debugger => {
                Some(ruleset(spec, version).map_err(ConfineError::Io)?)
            }
        };
        let mut filter = seccomp::build(seccomp::Rules {
            tracing: spec.purpose != Purpose::Program,
            signals_scoped: version >= 6,
            truncate_covered: version >= 3 || spec.purpose == Purpose::Attach,
        });
        let limits = Rlimits::new(&spec.limits, spec.sparse_memory, || {
            proc::tasks_of_user(unix::user())
        });
        let own_tasks = (unix::user() == 0 && spec.purpose == Purpose::Program)
            .then(|| u64::from(spec.limits.processes) * 8 + 32);
        let drops_capabilities = spec.purpose != Purpose::Attach;
        if spec.purpose == Purpose::Debugger {
            unix::adopt_orphans();
        }
        let mut command = unix::command(spec, &spec.program);
        // SAFETY: between fork and exec it only makes system calls and allocates nothing.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, move || {
                unix::same_addresses_every_time();
                unix::step_back();
                limits.enter()?;
                if drops_capabilities {
                    unix::drop_capabilities(own_tasks.is_some());
                }
                if let Some(tasks) = own_tasks {
                    unix::be_counted(tasks)?;
                }
                unix::die_with_parent()?;
                unix::forbid_new_privileges()?;
                if let Some(folders) = &folders {
                    landlock::enter(folders.raw())?;
                }
                filter.enter(false)
            });
        }
        let child = command.spawn().map_err(ConfineError::Start)?;
        let pid =
            i32::try_from(child.id()).map_err(|error| ConfineError::Io(io::Error::other(error)))?;
        let process = Self {
            pid,
            ticks_per_second: unix::setting(libc::_SC_CLK_TCK, 100),
            page_kib: unix::setting(libc::_SC_PAGESIZE, 4096) / 1024,
        };
        Ok((process, child))
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    pub fn usage(&self) -> Usage {
        proc::usage(self.pid, self.ticks_per_second, self.page_kib)
    }

    pub fn run_members(&self) -> Vec<i32> {
        proc::members(self.pid)
    }
}
