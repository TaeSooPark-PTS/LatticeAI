//! Holds a program that this one starts, and all that it starts, to this machine.
//!
//! The kernel filters the system calls of the program. Where an address decides, the call waits
//! for a keeper in this process, which reads the address and makes the call itself on the same
//! socket. The program has no way to change what was checked.

mod filter;
mod keeper;
mod sockets;

use std::io;
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::OnceLock;

use filter::Duties;
use keeper::Keeper;

/// What a program may connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Nothing,
    /// Services on the loopback address, and unix sockets that the program made itself.
    ThisMachine,
    /// One port of 127.0.0.1, and unix sockets that the program made itself.
    Port(u16),
}

/// What this system can do about it.
#[derive(Debug, Clone, Copy)]
struct Means {
    filter: bool,
    kept: bool,
    landlock: i64,
}

const LANDLOCK_VERSION: u32 = 1;
const LANDLOCK_RULE_PATH: u32 = 1;
const LANDLOCK_REFER: u64 = 1 << 13;
const LANDLOCK_ABSTRACT_UNIX: u64 = 1;

/// Turns the answer of a system call into a result.
fn done(answer: libc::c_long) -> io::Result<libc::c_long> {
    if answer < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(answer)
    }
}

fn owned(answer: libc::c_long) -> io::Result<OwnedFd> {
    let number = done(answer)? as RawFd;
    // SAFETY: the kernel has just made this descriptor for the caller, who alone knows it.
    Ok(unsafe { OwnedFd::from_raw_fd(number) })
}

/// Whether a program cannot get past its reach here.
///
/// A container may keep this process from its children's sockets, and an old kernel lets a
/// program write into the memory of others. [`hold`] then closes what it can.
pub fn is_held() -> bool {
    let means = means();
    means.filter && means.kept && means.landlock >= 2
}

fn means() -> Means {
    static MEANS: OnceLock<Means> = OnceLock::new();
    *MEANS.get_or_init(|| {
        let mut sizes = [0u16; 3];
        // SAFETY: the kernel writes three numbers of 16 bits to `sizes`.
        let known = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_GET_NOTIF_SIZES,
                0,
                sizes.as_mut_ptr(),
            )
        };
        // SAFETY: asking for the version takes no pointer.
        let landlock = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<u64>(),
                0usize,
                LANDLOCK_VERSION,
            )
        };
        Means {
            filter: known == 0,
            kept: known == 0 && sockets::can_borrow(),
            landlock,
        }
    })
}

/// Holds `command` to `reach`. If that cannot be prepared, the command does not start.
///
/// On a system without these filters the command stays as it is. [`is_held`] tells.
pub fn hold(command: &mut Command, reach: Reach) {
    let means = means();
    if !means.filter {
        return;
    }
    let mut setup = Setup::new(reach, means);
    // SAFETY: `enter` only makes system calls and uses memory that was prepared before the fork.
    unsafe {
        command.pre_exec(move || match &mut setup {
            Ok(setup) => setup.enter(),
            Err(code) => Err(io::Error::from_raw_os_error(*code)),
        });
    }
}

/// Everything the new process needs before it becomes the program.
struct Setup {
    rules: Vec<libc::sock_filter>,
    wall: Option<OwnedFd>,
    keeper: Option<OwnedFd>,
}

impl Setup {
    fn new(reach: Reach, means: Means) -> Result<Self, i32> {
        let prepare = || -> io::Result<Self> {
            let wall = wall(means.landlock)?;
            let duties = Duties {
                kept: means.kept && reach != Reach::Nothing,
                walled: wall.is_some(),
            };
            let keeper = duties.kept.then(|| Keeper::start(reach)).transpose()?;
            Ok(Self {
                rules: filter::rules(reach, duties),
                wall,
                keeper,
            })
        };
        prepare().map_err(|error| error.raw_os_error().unwrap_or(libc::EAGAIN))
    }

    fn enter(&mut self) -> io::Result<()> {
        // SAFETY: the call takes plain numbers.
        done(unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) }.into())?;
        if let Some(wall) = &self.wall {
            // SAFETY: the call takes a descriptor that this value owns.
            done(unsafe { libc::syscall(libc::SYS_landlock_restrict_self, wall.as_raw_fd(), 0) })?;
        }
        let program = libc::sock_fprog {
            len: self.rules.len() as u16,
            filter: self.rules.as_mut_ptr(),
        };
        let install = |flags: libc::c_ulong| {
            // SAFETY: `program` points to the rules, which outlive the call.
            done(unsafe {
                libc::syscall(
                    libc::SYS_seccomp,
                    libc::SECCOMP_SET_MODE_FILTER,
                    flags,
                    &program,
                )
            })
        };
        let Some(keeper) = &self.keeper else {
            return install(libc::SECCOMP_FILTER_FLAG_SPEC_ALLOW).map(|_| ());
        };
        let asked = libc::SECCOMP_FILTER_FLAG_SPEC_ALLOW | libc::SECCOMP_FILTER_FLAG_NEW_LISTENER;
        let patient = asked | libc::SECCOMP_FILTER_FLAG_WAIT_KILLABLE_RECV;
        let listener = match install(patient) {
            Err(error) if error.raw_os_error() == Some(libc::EINVAL) => install(asked)?,
            other => other?,
        };
        // WHY: the program must not hold the listener, so it closes when the program starts.
        keeper::hand_over(keeper.as_raw_fd(), listener as RawFd)
    }
}

/// A Landlock domain that keeps the program out of the memory of others. It closes no file.
fn wall(version: i64) -> io::Result<Option<OwnedFd>> {
    if version < 2 {
        return Ok(None);
    }
    let scoped = version >= 6;
    let rules: [u64; 3] = if scoped {
        [0, 0, LANDLOCK_ABSTRACT_UNIX]
    } else {
        [LANDLOCK_REFER, 0, 0]
    };
    // WHY: older kernels refuse a longer description only if its unknown end is not zero.
    let size = size_of::<u64>() * if scoped { 3 } else { 1 };
    // SAFETY: `rules` holds at least `size` bytes laid out as the kernel describes them.
    let wall = owned(unsafe {
        libc::syscall(libc::SYS_landlock_create_ruleset, rules.as_ptr(), size, 0)
    })?;
    if !scoped {
        // SAFETY: the path ends with a zero byte.
        let root =
            owned(unsafe { libc::open(c"/".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) }.into())?;
        let everywhere = Beneath {
            allowed: LANDLOCK_REFER,
            parent: root.as_raw_fd(),
        };
        // SAFETY: `everywhere` has the layout that the kernel describes for a path rule.
        done(unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                wall.as_raw_fd(),
                LANDLOCK_RULE_PATH,
                &everywhere,
                0,
            )
        })?;
    }
    Ok(Some(wall))
}

#[repr(C, packed)]
struct Beneath {
    allowed: u64,
    parent: RawFd,
}
