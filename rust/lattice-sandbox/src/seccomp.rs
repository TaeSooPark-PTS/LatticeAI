use lattice_harness_api::{HarnessError, HarnessResult};

pub const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
pub const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JEQ_K: u16 = 0x15;
const BPF_JGE_K: u16 = 0x35;
const BPF_JSET_K: u16 = 0x45;
const BPF_RET_K: u16 = 0x06;

const OFFSET_NR: u32 = 0;
const OFFSET_ARCH: u32 = 4;
const OFFSET_ARG0_LOW: u32 = 16;

const EPERM: u32 = 1;
const ENOSYS: u32 = 38;
const EAFNOSUPPORT: u32 = 97;
const AF_UNIX: u32 = 1;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;
const NAMESPACE_CLONE_FLAGS: u32 = 0x7E02_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeccompArch {
    X86_64,
    Aarch64,
}

impl SeccompArch {
    pub fn native() -> Option<Self> {
        if cfg!(target_arch = "x86_64") {
            Some(SeccompArch::X86_64)
        } else if cfg!(target_arch = "aarch64") {
            Some(SeccompArch::Aarch64)
        } else {
            None
        }
    }

    pub fn audit_arch(self) -> u32 {
        match self {
            SeccompArch::X86_64 => 0xC000_003E,
            SeccompArch::Aarch64 => 0xC000_00B7,
        }
    }

    fn table(self) -> SyscallTable {
        match self {
            SeccompArch::X86_64 => SyscallTable {
                denied: &[
                    ("ptrace", 101),
                    ("syslog", 103),
                    ("uselib", 134),
                    ("vhangup", 153),
                    ("pivot_root", 155),
                    ("acct", 163),
                    ("mount", 165),
                    ("umount2", 166),
                    ("swapon", 167),
                    ("swapoff", 168),
                    ("reboot", 169),
                    ("iopl", 172),
                    ("ioperm", 173),
                    ("init_module", 175),
                    ("delete_module", 176),
                    ("quotactl", 179),
                    ("lookup_dcookie", 212),
                    ("kexec_load", 246),
                    ("add_key", 248),
                    ("request_key", 249),
                    ("keyctl", 250),
                    ("unshare", 272),
                    ("perf_event_open", 298),
                    ("name_to_handle_at", 303),
                    ("open_by_handle_at", 304),
                    ("setns", 308),
                    ("process_vm_readv", 310),
                    ("process_vm_writev", 311),
                    ("finit_module", 313),
                    ("kexec_file_load", 320),
                    ("bpf", 321),
                    ("userfaultfd", 323),
                    ("io_uring_setup", 425),
                    ("io_uring_enter", 426),
                    ("io_uring_register", 427),
                    ("open_tree", 428),
                    ("move_mount", 429),
                    ("fsopen", 430),
                    ("fsconfig", 431),
                    ("fsmount", 432),
                    ("fspick", 433),
                    ("mount_setattr", 442),
                ],
                clone: 56,
                clone3: 435,
                socket: 41,
                x32_guard: true,
            },
            SeccompArch::Aarch64 => SyscallTable {
                denied: &[
                    ("lookup_dcookie", 18),
                    ("umount2", 39),
                    ("mount", 40),
                    ("pivot_root", 41),
                    ("vhangup", 58),
                    ("quotactl", 60),
                    ("acct", 89),
                    ("unshare", 97),
                    ("kexec_load", 104),
                    ("init_module", 105),
                    ("delete_module", 106),
                    ("syslog", 116),
                    ("ptrace", 117),
                    ("reboot", 142),
                    ("add_key", 217),
                    ("request_key", 218),
                    ("keyctl", 219),
                    ("swapon", 224),
                    ("swapoff", 225),
                    ("perf_event_open", 241),
                    ("name_to_handle_at", 264),
                    ("open_by_handle_at", 265),
                    ("setns", 268),
                    ("process_vm_readv", 270),
                    ("process_vm_writev", 271),
                    ("finit_module", 273),
                    ("bpf", 280),
                    ("userfaultfd", 282),
                    ("kexec_file_load", 294),
                    ("io_uring_setup", 425),
                    ("io_uring_enter", 426),
                    ("io_uring_register", 427),
                    ("open_tree", 428),
                    ("move_mount", 429),
                    ("fsopen", 430),
                    ("fsconfig", 431),
                    ("fsmount", 432),
                    ("fspick", 433),
                    ("mount_setattr", 442),
                ],
                clone: 220,
                clone3: 435,
                socket: 198,
                x32_guard: false,
            },
        }
    }
}

struct SyscallTable {
    denied: &'static [(&'static str, u32)],
    clone: u32,
    clone3: u32,
    socket: u32,
    x32_guard: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

impl SockFilter {
    const fn stmt(code: u16, k: u32) -> Self {
        Self {
            code,
            jt: 0,
            jf: 0,
            k,
        }
    }

    const fn jump(code: u16, k: u32, jt: u8, jf: u8) -> Self {
        Self { code, jt, jf, k }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeccompPolicy {
    pub arch: SeccompArch,
    pub deny_inet_sockets: bool,
}

/// Compiled classic BPF seccomp filter program enforcing sandbox syscall isolation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeccompProgram {
    pub filters: Vec<SockFilter>,
    pub denied_syscalls: Vec<&'static str>,
}

impl SeccompProgram {
    pub fn build(policy: SeccompPolicy) -> Self {
        let table = policy.arch.table();
        let errno = |code: u32| SockFilter::stmt(BPF_RET_K, SECCOMP_RET_ERRNO | code);
        let mut filters = vec![
            SockFilter::stmt(BPF_LD_W_ABS, OFFSET_ARCH),
            SockFilter::jump(BPF_JEQ_K, policy.arch.audit_arch(), 1, 0),
            SockFilter::stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS),
            SockFilter::stmt(BPF_LD_W_ABS, OFFSET_NR),
        ];
        if table.x32_guard {
            filters.push(SockFilter::jump(BPF_JGE_K, X32_SYSCALL_BIT, 0, 1));
            filters.push(errno(EPERM));
        }
        for (_, nr) in table.denied {
            filters.push(SockFilter::jump(BPF_JEQ_K, *nr, 0, 1));
            filters.push(errno(EPERM));
        }
        filters.push(SockFilter::jump(BPF_JEQ_K, table.clone3, 0, 1));
        filters.push(errno(ENOSYS));
        filters.push(SockFilter::jump(BPF_JEQ_K, table.clone, 0, 4));
        filters.push(SockFilter::stmt(BPF_LD_W_ABS, OFFSET_ARG0_LOW));
        filters.push(SockFilter::jump(BPF_JSET_K, NAMESPACE_CLONE_FLAGS, 0, 1));
        filters.push(errno(EPERM));
        filters.push(SockFilter::stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
        if policy.deny_inet_sockets {
            filters.push(SockFilter::jump(BPF_JEQ_K, table.socket, 0, 4));
            filters.push(SockFilter::stmt(BPF_LD_W_ABS, OFFSET_ARG0_LOW));
            filters.push(SockFilter::jump(BPF_JEQ_K, AF_UNIX, 0, 1));
            filters.push(SockFilter::stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
            filters.push(errno(EAFNOSUPPORT));
        }
        filters.push(SockFilter::stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
        let mut denied_syscalls: Vec<&'static str> =
            table.denied.iter().map(|(name, _)| *name).collect();
        denied_syscalls.push("clone3");
        Self {
            filters,
            denied_syscalls,
        }
    }

    pub fn native(deny_inet_sockets: bool) -> HarnessResult<Self> {
        let arch = SeccompArch::native().ok_or_else(|| {
            HarnessError::unsupported("seccomp filter is only built for x86_64 and aarch64")
        })?;
        Ok(Self::build(SeccompPolicy {
            arch,
            deny_inet_sockets,
        }))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.filters.len() * 8);
        for filter in &self.filters {
            out.extend_from_slice(&filter.code.to_ne_bytes());
            out.push(filter.jt);
            out.push(filter.jf);
            out.extend_from_slice(&filter.k.to_ne_bytes());
        }
        out
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn sealed_memfd(bytes: &[u8]) -> HarnessResult<std::os::fd::OwnedFd> {
    use std::io::{Seek, SeekFrom, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    // SAFETY: `memfd_create` receives a valid NUL-terminated static C string and bitflags.
    let raw = unsafe {
        libc::memfd_create(
            c"lattice-seccomp".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if raw < 0 {
        return Err(HarnessError::internal(format!(
            "memfd_create for the seccomp filter failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `raw` is a newly created non-negative file descriptor exclusively owned here.
    let owned = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut file = std::fs::File::from(owned);
    file.write_all(bytes)
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|error| HarnessError::internal(format!("write seccomp filter: {error}")))?;
    let seals = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL;
    // SAFETY: `file` owns a live memfd created with `MFD_ALLOW_SEALING`; `F_ADD_SEALS` takes an integer bitmask.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 {
        return Err(HarnessError::internal(format!(
            "seal seccomp filter: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(OwnedFd::from(file))
}

#[cfg(target_os = "linux")]
pub(crate) fn inherit_into_child(fd: libc::c_int) -> std::io::Result<()> {
    // SAFETY: Called in the post-fork `pre_exec` hook on a live parent-owned memfd to clear `FD_CLOEXEC`.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Data {
        nr: u32,
        arch: u32,
        arg0: u64,
    }

    fn word(data: &Data, offset: u32) -> u32 {
        match offset {
            OFFSET_NR => data.nr,
            OFFSET_ARCH => data.arch,
            OFFSET_ARG0_LOW => data.arg0 as u32,
            other => panic!("unexpected load offset {other}"),
        }
    }

    fn run(program: &SeccompProgram, data: &Data) -> u32 {
        let mut acc = 0u32;
        let mut pc = 0usize;
        loop {
            let ins = program.filters[pc];
            pc += 1;
            match ins.code {
                BPF_LD_W_ABS => acc = word(data, ins.k),
                BPF_RET_K => return ins.k,
                BPF_JEQ_K | BPF_JGE_K | BPF_JSET_K => {
                    let taken = match ins.code {
                        BPF_JEQ_K => acc == ins.k,
                        BPF_JGE_K => acc >= ins.k,
                        _ => acc & ins.k != 0,
                    };
                    pc += usize::from(if taken { ins.jt } else { ins.jf });
                }
                other => panic!("unknown opcode {other:#x}"),
            }
        }
    }

    fn call(arch: SeccompArch, nr: u32, arg0: u64) -> Data {
        Data {
            nr,
            arch: arch.audit_arch(),
            arg0,
        }
    }

    #[test]
    fn foreign_architectures_are_killed() {
        let program = SeccompProgram::build(SeccompPolicy {
            arch: SeccompArch::X86_64,
            deny_inet_sockets: true,
        });
        let foreign = Data {
            nr: 0,
            arch: SeccompArch::Aarch64.audit_arch(),
            arg0: 0,
        };
        assert_eq!(run(&program, &foreign), SECCOMP_RET_KILL_PROCESS);
    }

    #[test]
    fn dangerous_syscalls_return_eperm_and_ordinary_ones_pass() {
        for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
            let program = SeccompProgram::build(SeccompPolicy {
                arch,
                deny_inet_sockets: false,
            });
            for (name, nr) in arch.table().denied {
                assert_eq!(
                    run(&program, &call(arch, *nr, 0)),
                    SECCOMP_RET_ERRNO | EPERM,
                    "{arch:?} {name}"
                );
            }
            assert_eq!(run(&program, &call(arch, 1, 0)), SECCOMP_RET_ALLOW);
            assert_eq!(
                run(&program, &call(arch, arch.table().clone3, 0)),
                SECCOMP_RET_ERRNO | ENOSYS
            );
            assert!(program.denied_syscalls.contains(&"ptrace"));
            assert!(program.denied_syscalls.contains(&"clone3"));
        }
    }

    #[test]
    fn clone_is_allowed_for_threads_but_not_new_namespaces() {
        let arch = SeccompArch::X86_64;
        let program = SeccompProgram::build(SeccompPolicy {
            arch,
            deny_inet_sockets: false,
        });
        let thread_flags = 0x003D_0F00u64;
        assert_eq!(
            run(&program, &call(arch, 56, thread_flags)),
            SECCOMP_RET_ALLOW
        );
        let new_user_ns = 0x1000_0000u64;
        assert_eq!(
            run(&program, &call(arch, 56, new_user_ns)),
            SECCOMP_RET_ERRNO | EPERM
        );
        let new_net_ns = 0x4000_0000u64;
        assert_eq!(
            run(&program, &call(arch, 56, new_net_ns)),
            SECCOMP_RET_ERRNO | EPERM
        );
    }

    #[test]
    fn x32_abi_is_refused_on_x86_64() {
        let arch = SeccompArch::X86_64;
        let program = SeccompProgram::build(SeccompPolicy {
            arch,
            deny_inet_sockets: false,
        });
        assert_eq!(
            run(&program, &call(arch, X32_SYSCALL_BIT | 1, 0)),
            SECCOMP_RET_ERRNO | EPERM
        );
    }

    #[test]
    fn inet_sockets_are_refused_only_when_requested() {
        for arch in [SeccompArch::X86_64, SeccompArch::Aarch64] {
            let socket = arch.table().socket;
            let strict = SeccompProgram::build(SeccompPolicy {
                arch,
                deny_inet_sockets: true,
            });
            assert_eq!(
                run(&strict, &call(arch, socket, u64::from(AF_UNIX))),
                SECCOMP_RET_ALLOW
            );
            assert_eq!(
                run(&strict, &call(arch, socket, 2)),
                SECCOMP_RET_ERRNO | EAFNOSUPPORT
            );
            assert_eq!(
                run(&strict, &call(arch, socket, 10)),
                SECCOMP_RET_ERRNO | EAFNOSUPPORT
            );
            let open = SeccompProgram::build(SeccompPolicy {
                arch,
                deny_inet_sockets: false,
            });
            assert_eq!(run(&open, &call(arch, socket, 2)), SECCOMP_RET_ALLOW);
        }
    }

    #[test]
    fn serialized_program_is_eight_bytes_per_instruction() {
        let program = SeccompProgram::native(true).expect("native arch");
        let bytes = program.to_bytes();
        assert_eq!(bytes.len(), program.filters.len() * 8);
        assert_eq!(&bytes[..2], &BPF_LD_W_ABS.to_ne_bytes());
        assert_eq!(&bytes[4..8], &OFFSET_ARCH.to_ne_bytes());
        assert!(program.filters.len() < 256);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn memfd_holds_the_program_and_starts_at_offset_zero() {
        use std::io::Read;
        use std::os::fd::AsRawFd;

        let bytes = SeccompProgram::native(true).expect("native").to_bytes();
        let fd = sealed_memfd(&bytes).expect("memfd");
        // SAFETY: `fd` is an owned, open descriptor; F_GETFD only reads its flags.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        let mut file = std::fs::File::from(fd);
        let mut read = Vec::new();
        file.read_to_end(&mut read).expect("read");
        assert_eq!(read, bytes);
        // SAFETY: `file` owns the open memfd; F_GET_SEALS only reads its seal set.
        let seals = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) };
        assert_ne!(seals & libc::F_SEAL_WRITE, 0);
    }
}
