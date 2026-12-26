//! Cutting this process off from every network before it may see the desktop.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use lattice_control_core::protocol::NetworkIsolation;
use lattice_harness_api::{HarnessError, HarnessResult};

const DOCUMENTATION_NET: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const DISCARD_PORT: u16 = 9;

/// Whether no address can be reached, the machine itself included.
pub fn is_cut_off() -> bool {
    [DOCUMENTATION_NET, Ipv4Addr::LOCALHOST]
        .into_iter()
        .all(is_out_of_reach)
}

/// A refused connection counts as reachable, since only an answer from the other end can refuse.
/// Datagrams would tell nothing, because Windows applies its rules to them without a word.
fn is_out_of_reach(address: Ipv4Addr) -> bool {
    let address = SocketAddr::from((address, DISCARD_PORT));
    match TcpStream::connect_timeout(&address, Duration::from_millis(200)) {
        Ok(_) => false,
        Err(error) => !matches!(
            error.kind(),
            ErrorKind::ConnectionRefused | ErrorKind::TimedOut | ErrorKind::WouldBlock
        ),
    }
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

    pub fn isolate() -> HarnessResult<NetworkIsolation> {
        lattice_desktop_linux::confine::deny_network()?;
        Ok(NetworkIsolation::SystemCallFilter)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    pub fn isolate() -> HarnessResult<NetworkIsolation> {
        lattice_desktop_windows::confine::deny_network()?;
        Ok(NetworkIsolation::WindowsFilteringPlatform)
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

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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
