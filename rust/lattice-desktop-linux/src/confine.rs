//! Taking the network away from this process.
//!
//! An empty network namespace needs a user namespace, and from inside one the
//! kernel no longer tells which program another process runs. The target of
//! an input could then not be verified, so a system call filter is used here:
//! afterwards only sockets on this machine's file system can be made.

use lattice_harness_api::{HarnessError, HarnessResult};

#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc000_00b7;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const ARCH: u32 = 0;

/// System calls of the 32-bit ABI on the same machine carry this bit.
const X32: u32 = 0x4000_0000;
const LOAD: u16 = 0x20;
const EQUAL: u16 = 0x15;
const AT_LEAST: u16 = 0x35;
const RETURN: u16 = 0x06;
const NUMBER: u32 = 0;
const MACHINE: u32 = 4;
const FIRST_ARGUMENT: u32 = 16;
const ALLOW: u32 = 0x7fff_0000;
const KILL: u32 = 0x8000_0000;
const REFUSE: u32 = 0x0005_0000;

fn rule(code: u16, yes: u8, no: u8, value: u32) -> libc::sock_filter {
    libc::sock_filter {
        code,
        jt: yes,
        jf: no,
        k: value,
    }
}

fn rules() -> [libc::sock_filter; 13] {
    let refuse = REFUSE | libc::EACCES as u32;
    let missing = REFUSE | libc::ENOSYS as u32;
    [
        rule(LOAD, 0, 0, MACHINE),
        rule(EQUAL, 1, 0, ARCH),
        rule(RETURN, 0, 0, KILL),
        rule(LOAD, 0, 0, NUMBER),
        rule(AT_LEAST, 6, 0, X32),
        rule(EQUAL, 5, 0, libc::SYS_io_uring_setup as u32),
        rule(EQUAL, 1, 0, libc::SYS_socket as u32),
        rule(RETURN, 0, 0, ALLOW),
        rule(LOAD, 0, 0, FIRST_ARGUMENT),
        rule(EQUAL, 2, 0, libc::AF_UNIX as u32),
        rule(RETURN, 0, 0, refuse),
        rule(RETURN, 0, 0, missing),
        rule(RETURN, 0, 0, ALLOW),
    ]
}

/// Cuts every thread of this process and all its children off for good.
///
/// Sockets that are already open stay open, so this has to run first.
pub fn deny_network() -> HarnessResult<()> {
    if ARCH == 0 {
        return Err(HarnessError::unsupported(
            "network isolation on this processor",
        ));
    }
    let refused = || {
        HarnessError::unsupported(format!(
            "network isolation: {}",
            std::io::Error::last_os_error()
        ))
    };
    let mut rules = rules();
    let program = libc::sock_fprog {
        len: rules.len() as u16,
        filter: rules.as_mut_ptr(),
    };
    // SAFETY: Both calls take plain values, and `program` points to `rules`, which outlives them.
    let status = unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(refused());
        }
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_TSYNC,
            &program,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(refused())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;
    use std::net::{TcpListener, UdpSocket};
    use std::os::unix::net::UnixListener;

    const INSIDE: &str = "LATTICE_TEST_CONFINED";

    #[test]
    fn afterwards_only_local_sockets_can_be_made() {
        if std::env::var_os(INSIDE).is_none() {
            let own = std::env::current_exe().expect("own program");
            let status = std::process::Command::new(own)
                .args([
                    "--exact",
                    "confine::tests::afterwards_only_local_sockets_can_be_made",
                ])
                .env(INSIDE, "1")
                .status()
                .expect("run confined");
            assert!(status.success());
            return;
        }
        deny_network().expect("filter");
        let refused = |kind| kind == Some(ErrorKind::PermissionDenied);
        assert!(refused(
            UdpSocket::bind("0.0.0.0:0").err().map(|error| error.kind())
        ));
        assert!(refused(
            TcpListener::bind("[::1]:0").err().map(|error| error.kind())
        ));
        let path = std::env::temp_dir().join(format!("lattice-{}", std::process::id()));
        assert!(UnixListener::bind(&path).is_ok());
        assert!(std::fs::remove_file(&path).is_ok());
        let parent = std::os::unix::process::parent_id();
        assert!(std::fs::read_link(format!("/proc/{parent}/exe")).is_ok());
    }
}
