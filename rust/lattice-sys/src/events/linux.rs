use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use super::SystemChange;

const MEMORY_PRESSURE: &str = "/proc/pressure/memory";
const PLATFORM_PROFILE: &str = "/sys/firmware/acpi/platform_profile";
/// 200 ms of stalled time within any 2 s, the shortest window that needs no privilege.
const PRESSURE_TRIGGER: &[u8] = b"some 200000 2000000\0";

pub(super) struct Source {
    devices: Option<OwnedFd>,
    memory: Option<File>,
    profile: Option<File>,
}

impl Source {
    pub(super) fn open() -> Option<Self> {
        let source = Self {
            devices: device_events(),
            memory: memory_trigger(),
            profile: File::open(PLATFORM_PROFILE).ok(),
        };
        let any = source.devices.is_some() || source.memory.is_some() || source.profile.is_some();
        any.then_some(source)
    }

    pub(super) fn wait(&mut self) -> Option<SystemChange> {
        if let Some(profile) = &mut self.profile {
            drain_file(profile);
        }
        let mut watched = [
            poll_entry(self.devices.as_ref().map(AsRawFd::as_raw_fd), libc::POLLIN),
            poll_entry(self.memory.as_ref().map(AsRawFd::as_raw_fd), libc::POLLPRI),
            poll_entry(self.profile.as_ref().map(AsRawFd::as_raw_fd), libc::POLLPRI),
        ];
        // SAFETY: `watched` is a live array of three initialised `pollfd` and its length is passed; entries with fd -1 are skipped.
        let ready = unsafe { libc::poll(watched.as_mut_ptr(), 3, -1) };
        if ready < 0 {
            let interrupted =
                std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
            return interrupted.then(SystemChange::default);
        }
        let mut change = SystemChange::default();
        if watched[0].revents != 0 {
            match self.devices.as_ref().and_then(power_related) {
                Some(related) => change.power |= related,
                None => self.devices = None,
            }
        }
        if watched[1].revents & libc::POLLPRI != 0 {
            change.memory = true;
        } else if watched[1].revents != 0 {
            self.memory = None;
        }
        if watched[2].revents & libc::POLLPRI != 0 {
            change.power = true;
        } else if watched[2].revents != 0 {
            self.profile = None;
        }
        let alive = self.devices.is_some() || self.memory.is_some() || self.profile.is_some();
        (alive || change.any()).then_some(change)
    }
}

fn poll_entry(fd: Option<RawFd>, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: fd.unwrap_or(-1),
        events,
        revents: 0,
    }
}

fn drain_file(file: &mut File) {
    let mut text = [0u8; 64];
    if file.seek(SeekFrom::Start(0)).is_ok() {
        while file.read(&mut text).is_ok_and(|read| read > 0) {}
    }
}

fn memory_trigger() -> Option<File> {
    let mut file = File::options()
        .read(true)
        .write(true)
        .open(MEMORY_PRESSURE)
        .ok()?;
    file.write_all(PRESSURE_TRIGGER).ok()?;
    Some(file)
}

fn device_events() -> Option<OwnedFd> {
    let kind = libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
    // SAFETY: `socket` takes plain integers and returns a new descriptor or -1.
    let raw = unsafe { libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_KOBJECT_UEVENT) };
    if raw < 0 {
        return None;
    }
    // SAFETY: `raw` is a descriptor just created for this call and owned by nobody else.
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: `sockaddr_nl` is plain data for which all zero bytes are a valid value.
    let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    address.nl_family = libc::sa_family_t::try_from(libc::AF_NETLINK).ok()?;
    address.nl_groups = 1;
    let length = libc::socklen_t::try_from(std::mem::size_of_val(&address)).ok()?;
    // SAFETY: `address` is a live `sockaddr_nl` and `length` is its exact size.
    let bound = unsafe {
        libc::bind(
            socket.as_raw_fd(),
            std::ptr::from_ref(&address).cast(),
            length,
        )
    };
    (bound == 0).then_some(socket)
}

/// Reads every waiting device message. `None` means that the socket is unusable.
fn power_related(socket: &OwnedFd) -> Option<bool> {
    let mut related = false;
    let mut buffer = [0u8; 8 * 1024];
    loop {
        // SAFETY: `buffer` has exactly the given number of writable bytes and the descriptor is live.
        let read = unsafe {
            libc::recv(
                socket.as_raw_fd(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                0,
            )
        };
        let Ok(read) = usize::try_from(read) else {
            let error = std::io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::EAGAIN) => Some(related),
                Some(libc::ENOBUFS) => Some(true),
                Some(libc::EINTR) => continue,
                _ => None,
            };
        };
        if read == 0 {
            return None;
        }
        related |= buffer
            .get(..read)
            .is_some_and(crate::parse::is_power_uevent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opened_subscription_has_a_source_to_wait_on() {
        if let Some(source) = Source::open() {
            assert!(
                source.devices.is_some() || source.memory.is_some() || source.profile.is_some()
            );
        }
    }
}
