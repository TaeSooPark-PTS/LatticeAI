//! Cutting this process off from every network before it may see the desktop.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

use lattice_control_core::protocol::NetworkIsolation;
use lattice_harness_api::{HarnessError, HarnessResult};

const DOCUMENTATION_NET: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const DISCARD_PORT: u16 = 9;

/// Whether no address can be reached, the machine itself included.
///
/// A refused connection counts as reachable, since only an answer from the
/// other end can refuse.
pub fn is_cut_off() -> bool {
    let outside = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|socket| socket.connect((DOCUMENTATION_NET, DISCARD_PORT)))
        .is_err();
    let own = SocketAddr::from((Ipv4Addr::LOCALHOST, DISCARD_PORT));
    let local = match TcpStream::connect_timeout(&own, Duration::from_millis(200)) {
        Ok(_) => false,
        Err(error) => !matches!(
            error.kind(),
            ErrorKind::ConnectionRefused | ErrorKind::TimedOut | ErrorKind::WouldBlock
        ),
    };
    outside && local
}

/// Cuts the process off and proves it by trying to connect.
///
/// It has to run before any thread starts, because a thread that already runs
/// would keep its network.
pub fn isolate() -> HarnessResult<NetworkIsolation> {
    let how = platform::isolate()?;
    if is_cut_off() {
        Ok(how)
    } else {
        Err(HarnessError::unsupported(
            "desktop control, because the network could not be cut off",
        ))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    fn write(path: &str, text: &str) -> HarnessResult<()> {
        std::fs::write(path, text)
            .map_err(|error| HarnessError::unsupported(format!("network isolation: {error}")))
    }

    pub fn isolate() -> HarnessResult<NetworkIsolation> {
        // SAFETY: getuid and getgid take no arguments and cannot fail.
        let (user, group) = unsafe { (libc::getuid(), libc::getgid()) };
        // SAFETY: unshare takes only flags and reports failure through its result.
        if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) } != 0 {
            let error = std::io::Error::last_os_error();
            return Err(HarnessError::unsupported(format!(
                "network isolation: {error}"
            )));
        }
        write("/proc/self/setgroups", "deny")?;
        write("/proc/self/uid_map", &format!("{user} {user} 1"))?;
        write("/proc/self/gid_map", &format!("{group} {group} 1"))?;
        Ok(NetworkIsolation::EmptyNetworkNamespace)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn isolate() -> HarnessResult<NetworkIsolation> {
        lattice_desktop_macos::sandbox::deny_network()?;
        Ok(NetworkIsolation::Seatbelt)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;

    pub fn isolate() -> HarnessResult<NetworkIsolation> {
        Err(HarnessError::unsupported(
            "network isolation of desktop control on this platform",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_process_is_not_cut_off() {
        assert!(!is_cut_off());
    }
}
