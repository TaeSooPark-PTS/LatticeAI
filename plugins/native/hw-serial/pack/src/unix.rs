//! Serial ports on macOS and Linux.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

use crate::port::{broken, Flow, Line, Parity, Settings, Wire};

/// An open port that no other program can open meanwhile.
#[derive(Debug)]
pub struct UnixLine {
    file: File,
}

fn checked(answer: libc::c_int) -> std::io::Result<()> {
    if answer < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn refused(error: &std::io::Error) -> PackError {
    match error.kind() {
        ErrorKind::NotFound => {
            PackError::new(ErrorCode::NotFound, "there is no such port").at("/port")
        }
        ErrorKind::PermissionDenied => PackError::new(
            ErrorCode::Unavailable,
            "the system or the sandbox of the application does not let packs open this port",
        )
        .at("/port"),
        ErrorKind::ResourceBusy => {
            PackError::new(ErrorCode::Conflict, "another program uses this port").at("/port")
        }
        _ => broken(error).at("/port"),
    }
}

#[cfg(target_os = "linux")]
fn speed(baud: u32) -> Option<libc::speed_t> {
    Some(match baud {
        300 => libc::B300,
        1_200 => libc::B1200,
        2_400 => libc::B2400,
        4_800 => libc::B4800,
        9_600 => libc::B9600,
        19_200 => libc::B19200,
        38_400 => libc::B38400,
        57_600 => libc::B57600,
        115_200 => libc::B115200,
        230_400 => libc::B230400,
        460_800 => libc::B460800,
        921_600 => libc::B921600,
        _ => return None,
    })
}

#[cfg(not(target_os = "linux"))]
fn speed(baud: u32) -> Option<libc::speed_t> {
    (baud > 0).then(|| libc::speed_t::from(baud))
}

/// Opens and sets up a port. The caller has the approval of the owner.
pub fn open(path: &Path, settings: &Settings) -> PackResult<UnixLine> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| refused(&error))?;
    let kind = file
        .metadata()
        .map_err(|error| refused(&error))?
        .file_type();
    if !kind.is_char_device() {
        return Err(PackError::invalid("is not a serial port").at("/port"));
    }
    let line = UnixLine { file };
    line.set_up(settings).map_err(|error| match error.kind() {
        ErrorKind::Unsupported => {
            PackError::unsupported("this port cannot have these settings").at("/baud")
        }
        _ => refused(&error),
    })?;
    Ok(line)
}

impl UnixLine {
    fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    fn set_up(&self, settings: &Settings) -> std::io::Result<()> {
        let fd = self.fd();
        // SAFETY: `flock` takes the number of an open file and touches no memory.
        checked(unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) }).map_err(|error| {
            if error.kind() == ErrorKind::WouldBlock {
                ErrorKind::ResourceBusy.into()
            } else {
                error
            }
        })?;
        // SAFETY: this request has no argument, so the call touches no memory.
        checked(unsafe { libc::ioctl(fd, libc::TIOCEXCL as _) })?;
        // SAFETY: the structure holds numbers only, for which zero is valid.
        let mut state: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `state` is a termios structure that the call fills.
        checked(unsafe { libc::tcgetattr(fd, &mut state) })?;
        // SAFETY: `state` was filled just now.
        unsafe { libc::cfmakeraw(&mut state) };
        let speed = speed(settings.baud).ok_or(ErrorKind::Unsupported)?;
        // SAFETY: `state` is a filled termios structure.
        checked(unsafe { libc::cfsetispeed(&mut state, speed) })?;
        // SAFETY: `state` is a filled termios structure.
        checked(unsafe { libc::cfsetospeed(&mut state, speed) })?;
        let mut flag = |bit: libc::tcflag_t, on: bool| {
            if on {
                state.c_cflag |= bit;
            } else {
                state.c_cflag &= !bit;
            }
        };
        flag(libc::CSIZE, false);
        flag(
            if settings.data_bits == 7 {
                libc::CS7
            } else {
                libc::CS8
            },
            true,
        );
        flag(libc::PARENB, settings.parity != Parity::None);
        flag(libc::PARODD, settings.parity == Parity::Odd);
        flag(libc::CSTOPB, settings.stop_bits == 2);
        flag(libc::CRTSCTS, settings.flow == Flow::Hardware);
        flag(libc::CREAD | libc::CLOCAL, true);
        // WHY: with this flag the system drops DTR when the port closes, which resets many boards again.
        flag(libc::HUPCL, false);
        let software = settings.flow == Flow::Software;
        state.c_iflag &= !(libc::IXON | libc::IXOFF | libc::IXANY);
        if software {
            state.c_iflag |= libc::IXON | libc::IXOFF;
        }
        // SAFETY: `state` is a filled termios structure that the call only reads.
        checked(unsafe { libc::tcsetattr(fd, libc::TCSANOW, &state) })?;
        for (wire, bit) in [
            (settings.dtr, libc::TIOCM_DTR),
            (settings.rts, libc::TIOCM_RTS),
        ] {
            let request = match wire {
                Wire::Leave => continue,
                Wire::On => libc::TIOCMBIS,
                Wire::Off => libc::TIOCMBIC,
            };
            // SAFETY: the request reads one number, and `bit` lives through the call.
            checked(unsafe { libc::ioctl(fd, request as _, &bit) })?;
        }
        Ok(())
    }

    /// Waits until the port can be read or written.
    fn ready(&self, events: libc::c_short, patience: Duration) -> PackResult<bool> {
        let mut entry = libc::pollfd {
            fd: self.fd(),
            events,
            revents: 0,
        };
        let millis = libc::c_int::try_from(patience.as_millis()).unwrap_or(libc::c_int::MAX);
        // SAFETY: `entry` is one valid structure, and the count says one.
        let answer = unsafe { libc::poll(&mut entry, 1, millis) };
        if answer < 0 {
            let error = std::io::Error::last_os_error();
            return if error.kind() == ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(broken(&error))
            };
        }
        if entry.revents & events == 0 && entry.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return Err(gone());
        }
        Ok(entry.revents & events != 0)
    }
}

fn gone() -> PackError {
    PackError::new(ErrorCode::Unavailable, "the device was unplugged")
}

impl Drop for UnixLine {
    /// Linux keeps the refusal of other programs for as long as anything holds the port, such as
    /// the far end of a pseudo-terminal.
    fn drop(&mut self) {
        // SAFETY: this request has no argument, so the call touches no memory.
        unsafe { libc::ioctl(self.fd(), libc::TIOCNXCL as _) };
    }
}

impl Line for UnixLine {
    fn read(&mut self, buffer: &mut [u8], patience: Duration) -> PackResult<usize> {
        if !self.ready(libc::POLLIN, patience)? {
            return Ok(0);
        }
        match self.file.read(buffer) {
            Ok(0) => Err(gone()),
            Ok(count) => Ok(count),
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                Ok(0)
            }
            Err(error) => Err(broken(&error)),
        }
    }

    fn write(&mut self, mut bytes: &[u8], patience: Duration) -> PackResult<()> {
        let until = Instant::now() + patience;
        while !bytes.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(PackError::new(
                    ErrorCode::TimedOut,
                    "the device does not take more bytes",
                ));
            }
            if !self.ready(libc::POLLOUT, left)? {
                continue;
            }
            match self.file.write(bytes) {
                Ok(count) => bytes = bytes.get(count..).unwrap_or_default(),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(error) => return Err(broken(&error)),
            }
        }
        Ok(())
    }
}
