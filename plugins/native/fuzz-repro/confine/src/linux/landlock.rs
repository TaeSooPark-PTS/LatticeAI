//! The folder rules of the Linux sandbox: Landlock, spoken directly through system calls.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const CREATE_RULESET_VERSION: u32 = 1;
const RULE_PATH_BENEATH: u32 = 1;

const EXECUTE: u64 = 1;
const WRITE_FILE: u64 = 1 << 1;
const READ_FILE: u64 = 1 << 2;
const READ_DIR: u64 = 1 << 3;
/// Every right of the first version of Landlock.
const FIRST_VERSION: u64 = (1 << 13) - 1;
const REFER: u64 = 1 << 13;
const TRUNCATE: u64 = 1 << 14;
const IOCTL_DEV: u64 = 1 << 15;
const MAKE_CHAR: u64 = 1 << 6;
const MAKE_BLOCK: u64 = 1 << 11;
const NET_BIND_AND_CONNECT: u64 = 0b11;
const SCOPE_SOCKETS_AND_SIGNALS: u64 = 0b11;

/// What a path may be used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    /// Read and run.
    Read,
    /// Read and change, without running.
    Write,
    /// A device: read, write and control.
    Device,
}

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// Version of Landlock in this kernel, or why there is none.
pub(super) fn version() -> io::Result<u32> {
    // SAFETY: the kernel documents a null pointer and a size of zero for asking the version.
    let answer = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0_usize,
            CREATE_RULESET_VERSION,
        )
    };
    u32::try_from(answer)
        .ok()
        .filter(|version| *version > 0)
        .ok_or_else(io::Error::last_os_error)
}

/// Folder rules for one run. Everything that has no rule is forbidden.
pub(super) struct Ruleset {
    fd: OwnedFd,
    handled: u64,
}

impl Ruleset {
    pub fn new(version: u32) -> io::Result<Self> {
        let mut handled = FIRST_VERSION;
        if version >= 2 {
            handled |= REFER;
        }
        if version >= 3 {
            handled |= TRUNCATE;
        }
        if version >= 5 {
            handled |= IOCTL_DEV;
        }
        let attr = RulesetAttr {
            handled_access_fs: handled,
            handled_access_net: if version >= 4 {
                NET_BIND_AND_CONNECT
            } else {
                0
            },
            scoped: if version >= 6 {
                SCOPE_SOCKETS_AND_SIGNALS
            } else {
                0
            },
        };
        // SAFETY: `attr` lives through the call and its size is passed with it.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::from_ref(&attr),
                std::mem::size_of::<RulesetAttr>(),
                0_u32,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = i32::try_from(fd).map_err(io::Error::other)?;
        Ok(Self {
            // SAFETY: the kernel just made this descriptor for us and nothing else owns it.
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
            handled,
        })
    }

    /// Allows a path and everything beneath it. A path that does not exist is skipped, because
    /// systems differ in what they have.
    pub fn allow(&self, path: &Path, access: Access) -> io::Result<()> {
        let name = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
        let Some(target) = open_path(&name) else {
            return Ok(());
        };
        // SAFETY: `target` is open and `stat` is a plain structure the call fills.
        let is_folder = unsafe {
            let mut stat: libc::stat = std::mem::zeroed();
            libc::fstat(target.as_raw_fd(), &mut stat) == 0
                && stat.st_mode & libc::S_IFMT == libc::S_IFDIR
        };
        self.add(target.as_raw_fd(), rights(access, is_folder) & self.handled)
    }

    fn add(&self, target: i32, allowed: u64) -> io::Result<()> {
        add_rule(self.fd.as_raw_fd(), target, allowed)
    }

    pub fn raw(&self) -> i32 {
        self.fd.as_raw_fd()
    }
}

fn rights(access: Access, is_folder: bool) -> u64 {
    let file = match access {
        Access::Read => EXECUTE | READ_FILE,
        Access::Write => READ_FILE | WRITE_FILE | TRUNCATE,
        Access::Device => READ_FILE | WRITE_FILE | TRUNCATE | IOCTL_DEV,
    };
    match (is_folder, access) {
        (false, _) => file,
        (true, Access::Write) => {
            (FIRST_VERSION | REFER | TRUNCATE) & !(EXECUTE | MAKE_CHAR | MAKE_BLOCK)
        }
        (true, _) => file | READ_DIR,
    }
}

fn open_path(name: &CString) -> Option<OwnedFd> {
    // SAFETY: `name` is a terminated string, and the descriptor that comes back is ours alone.
    unsafe {
        let fd = libc::open(name.as_ptr(), libc::O_PATH | libc::O_CLOEXEC);
        (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
    }
}

fn add_rule(ruleset: i32, target: i32, allowed: u64) -> io::Result<()> {
    let attr = PathBeneathAttr {
        allowed_access: allowed,
        parent_fd: target,
    };
    // SAFETY: `attr` lives through the call and has the packed layout the kernel documents.
    let answer = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset,
            RULE_PATH_BENEATH,
            std::ptr::from_ref(&attr),
            0_u32,
        )
    };
    if answer == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Puts the calling thread under the rules, for good. Lets it read its own folder in `/proc` first.
///
/// Runs between fork and exec, so it only makes system calls.
pub(super) fn enter(ruleset: i32) -> io::Result<()> {
    // SAFETY: the path is a terminated literal, and the descriptor is closed by exec.
    let own = unsafe { libc::open(c"/proc/self".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if own >= 0 {
        add_rule(ruleset, own, READ_FILE | READ_DIR)?;
    }
    // SAFETY: the call takes a descriptor and a flag word, no memory.
    let answer = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset, 0_u32) };
    if answer == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
