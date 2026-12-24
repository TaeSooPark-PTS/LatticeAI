//! The system call rules of the Linux sandbox: a small filter program for the kernel.

use std::io;

use libc::sock_filter;

const LOAD_WORD: u16 = 0x20;
const JUMP_EQUAL: u16 = 0x15;
const JUMP_GREATER_OR_EQUAL: u16 = 0x35;
const JUMP_ANY_BIT: u16 = 0x45;
const AND: u16 = 0x54;
const RETURN: u16 = 0x06;

const ALLOW: u32 = 0x7fff_0000;
const FAIL: u32 = 0x0005_0000;
const KILL: u32 = 0x8000_0000;

const OFFSET_NUMBER: u32 = 0;
const OFFSET_ARCH: u32 = 4;

#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc000_00b7;

/// The first number of the second, 32-bit pointer interface of x86-64, which would bypass the list.
const X32: u32 = 0x4000_0000;

const NEW_NAMESPACES: u32 = 0x7e02_0000;

/// Low half of a system call's argument. Both supported processors are little-endian.
const fn argument(index: u32) -> u32 {
    16 + index * 8
}

const fn op(code: u16, jt: u8, jf: u8, k: u32) -> sock_filter {
    sock_filter { code, jt, jf, k }
}

/// Which calls a run needs beyond an ordinary program.
#[derive(Debug, Clone, Copy)]
pub(super) struct Rules {
    /// The program is a debugger.
    pub tracing: bool,
    /// The folder rules already keep signals inside the sandbox.
    pub signals_scoped: bool,
    /// The folder rules already cover cutting a file short.
    pub truncate_covered: bool,
}

/// A filter that is ready to be entered. Built before the fork, entered after it.
pub(super) struct Filter {
    code: Vec<sock_filter>,
    /// Places where the child writes its own process number.
    own_pid: Vec<usize>,
}

struct Builder {
    code: Vec<sock_filter>,
    own_pid: Vec<usize>,
}

impl Builder {
    fn new() -> Self {
        Self {
            code: vec![
                op(LOAD_WORD, 0, 0, OFFSET_ARCH),
                op(JUMP_EQUAL, 1, 0, ARCH),
                op(RETURN, 0, 0, KILL),
                op(LOAD_WORD, 0, 0, OFFSET_NUMBER),
                op(JUMP_GREATER_OR_EQUAL, 0, 1, X32),
                op(RETURN, 0, 0, KILL),
            ],
            own_pid: Vec::new(),
        }
    }

    /// Makes a call fail with `errno`.
    fn fail(&mut self, number: libc::c_long, errno: i32) {
        self.code.extend([
            op(JUMP_EQUAL, 0, 1, number as u32),
            op(RETURN, 0, 0, FAIL | errno as u32),
        ]);
    }

    /// Adds checks that run only for one call. The checks must keep the number out of the way:
    /// whatever they load, the call ends inside them.
    fn only_for(&mut self, number: libc::c_long, checks: &[sock_filter]) {
        let skip = u8::try_from(checks.len()).unwrap_or(u8::MAX);
        self.code.push(op(JUMP_EQUAL, 0, skip, number as u32));
        self.code.extend_from_slice(checks);
    }

    /// Lets a call signal only the calling process itself.
    fn only_own_pid(&mut self, number: libc::c_long) {
        self.only_for(
            number,
            &[
                op(LOAD_WORD, 0, 0, argument(0)),
                op(JUMP_EQUAL, 1, 0, 0),
                op(JUMP_EQUAL, 0, 1, u32::MAX),
                op(RETURN, 0, 0, ALLOW),
                op(RETURN, 0, 0, FAIL | libc::EPERM as u32),
            ],
        );
        self.own_pid.push(self.code.len() - 3);
    }

    fn finish(mut self) -> Filter {
        self.code.push(op(RETURN, 0, 0, ALLOW));
        Filter {
            code: self.code,
            own_pid: self.own_pid,
        }
    }
}

/// Calls that no confined program needs, and that reach the kernel, other programs or the network.
const FORBIDDEN: &[libc::c_long] = &[
    libc::SYS_socket,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_chroot,
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_kexec_load,
    libc::SYS_userfaultfd,
    libc::SYS_open_by_handle_at,
    libc::SYS_name_to_handle_at,
    libc::SYS_reboot,
    libc::SYS_swapon,
    libc::SYS_swapoff,
    libc::SYS_acct,
    libc::SYS_quotactl,
    libc::SYS_syslog,
    libc::SYS_settimeofday,
    libc::SYS_clock_settime,
    libc::SYS_clock_adjtime,
    libc::SYS_adjtimex,
    libc::SYS_fanotify_init,
    libc::SYS_pidfd_getfd,
    libc::SYS_pidfd_send_signal,
    libc::SYS_kcmp,
    libc::SYS_setpriority,
    libc::SYS_ioprio_set,
    libc::SYS_shmget,
    libc::SYS_msgget,
    libc::SYS_semget,
    libc::SYS_vhangup,
    libc::SYS_sethostname,
    libc::SYS_setdomainname,
];

/// Calls that only a debugger needs.
const TRACING: &[libc::c_long] = &[
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_setpgid,
    libc::SYS_setsid,
    libc::SYS_memfd_create,
];

pub(super) fn build(rules: Rules) -> Filter {
    let mut filter = Builder::new();
    for number in FORBIDDEN {
        filter.fail(*number, libc::EPERM);
    }
    if !rules.tracing {
        for number in TRACING {
            filter.fail(*number, libc::EPERM);
        }
    }
    filter.fail(libc::SYS_clone3, libc::ENOSYS);
    filter.fail(libc::SYS_openat2, libc::ENOSYS);
    filter.only_for(
        libc::SYS_clone,
        &[
            op(LOAD_WORD, 0, 0, argument(0)),
            op(JUMP_ANY_BIT, 0, 1, NEW_NAMESPACES),
            op(RETURN, 0, 0, FAIL | libc::EPERM as u32),
            op(RETURN, 0, 0, ALLOW),
        ],
    );
    filter.only_for(
        libc::SYS_prlimit64,
        &[
            op(LOAD_WORD, 0, 0, argument(0)),
            op(JUMP_EQUAL, 1, 0, 0),
            op(RETURN, 0, 0, FAIL | libc::EPERM as u32),
            op(RETURN, 0, 0, ALLOW),
        ],
    );
    filter.only_for(
        libc::SYS_ioctl,
        &[
            op(LOAD_WORD, 0, 0, argument(1)),
            op(JUMP_EQUAL, 1, 0, libc::TIOCSTI as u32),
            op(JUMP_EQUAL, 0, 1, 0x541c),
            op(RETURN, 0, 0, FAIL | libc::EPERM as u32),
            op(RETURN, 0, 0, ALLOW),
        ],
    );
    if !rules.truncate_covered {
        filter.fail(libc::SYS_truncate, libc::EACCES);
        #[cfg(target_arch = "x86_64")]
        filter.only_for(libc::SYS_open, &truncating_read(1));
        filter.only_for(libc::SYS_openat, &truncating_read(2));
    }
    if !rules.signals_scoped && !rules.tracing {
        filter.only_own_pid(libc::SYS_kill);
        filter.only_own_pid(libc::SYS_tgkill);
        filter.fail(libc::SYS_tkill, libc::EPERM);
        filter.fail(libc::SYS_rt_sigqueueinfo, libc::EPERM);
        filter.fail(libc::SYS_rt_tgsigqueueinfo, libc::EPERM);
    }
    filter.finish()
}

/// Refuses to open a file for reading and empty it at once, which old folder rules do not see.
fn truncating_read(flags: u32) -> [sock_filter; 5] {
    [
        op(LOAD_WORD, 0, 0, argument(flags)),
        op(AND, 0, 0, (libc::O_TRUNC | libc::O_ACCMODE) as u32),
        op(JUMP_EQUAL, 0, 1, (libc::O_TRUNC | libc::O_RDONLY) as u32),
        op(RETURN, 0, 0, FAIL | libc::EACCES as u32),
        op(RETURN, 0, 0, ALLOW),
    ]
}

/// A filter for a process that only computes: no network and no new programs.
pub(super) fn build_seal() -> Filter {
    let mut filter = Builder::new();
    for number in [
        libc::SYS_socket,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_sendto,
        libc::SYS_sendmsg,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_io_uring_setup,
        libc::SYS_bpf,
    ] {
        filter.fail(number, libc::EPERM);
    }
    filter.finish()
}

impl Filter {
    /// Puts the calling thread, or with `all_threads` the whole process, under the filter for good.
    ///
    /// May run between fork and exec: it only writes to memory it owns and makes system calls.
    pub fn enter(&mut self, all_threads: bool) -> io::Result<()> {
        // SAFETY: getpid has no arguments and cannot fail.
        let pid = unsafe { libc::getpid() } as u32;
        for place in &self.own_pid {
            if let Some(check) = self.code.get_mut(*place) {
                check.k = pid;
            }
        }
        let program = libc::sock_fprog {
            len: self.code.len() as u16,
            filter: self.code.as_mut_ptr(),
        };
        let flags: libc::c_ulong = if all_threads {
            libc::SECCOMP_FILTER_FLAG_TSYNC
        } else {
            0
        };
        // SAFETY: `program` points at `len` filter instructions that live through the call.
        let answer = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                flags,
                std::ptr::from_ref(&program),
            )
        };
        if answer == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}
