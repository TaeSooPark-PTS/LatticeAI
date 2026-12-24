//! Serial ports: how one is named, set up and opened.
//!
//! Nothing here looks for ports. A port is opened only by its full name, once per approval.

use std::time::Duration;

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flow {
    #[default]
    None,
    Hardware,
    Software,
}

/// What happens to a control line after the port is open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wire {
    /// Left as the system sets it when the port opens.
    #[default]
    Leave,
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub baud: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow: Flow,
    pub dtr: Wire,
    pub rts: Wire,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            baud: 9_600,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
            flow: Flow::None,
            dtr: Wire::Leave,
            rts: Wire::Leave,
        }
    }
}

impl Settings {
    /// Most bytes per second that the line can carry.
    pub fn bytes_per_second(&self) -> u32 {
        let parity = u32::from(self.parity != Parity::None);
        let bits = 1 + u32::from(self.data_bits) + parity + u32::from(self.stop_bits);
        (self.baud / bits).max(1)
    }
}

/// An open port.
pub trait Line {
    /// Waits up to `patience` for bytes. None means that none came.
    fn read(&mut self, buffer: &mut [u8], patience: Duration) -> PackResult<usize>;

    /// Hands all bytes to the system, which sends them at the speed of the line.
    fn write(&mut self, bytes: &[u8], patience: Duration) -> PackResult<()>;
}

/// The one way to open a port.
pub trait Ports: Default {
    fn open(&self, name: &str, settings: &Settings) -> PackResult<Box<dyn Line>>;
}

/// Checks that a name is the full name of a serial port. Terminals, disks and patterns are refused.
pub fn check_name(name: &str) -> PackResult<()> {
    let plain = |rest: &str| {
        !rest.is_empty()
            && !rest.starts_with('.')
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-:+".contains(&byte))
    };
    let numbered = |rest: &str| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit());
    let after = |start: &str| name.strip_prefix(start);
    let known = after("/dev/cu.").is_some_and(plain)
        || after("/dev/tty.").is_some_and(plain)
        || after("/dev/serial/by-id/").is_some_and(plain)
        || after("/dev/serial/by-path/").is_some_and(plain)
        || ["ttyUSB", "ttyACM", "ttyS", "ttyAMA", "rfcomm"]
            .iter()
            .any(|kind| after(&format!("/dev/{kind}")).is_some_and(numbered))
        || after("COM").is_some_and(numbered);
    if known && name.len() <= 200 {
        Ok(())
    } else {
        Err(PackError::invalid(
            "is not the full name of a serial port, such as /dev/cu.usbserial-10, /dev/ttyUSB0 or COM3",
        )
        .at("/port"))
    }
}

/// Error for a port that stopped working.
pub fn broken(error: &std::io::Error) -> PackError {
    PackError::new(ErrorCode::Unavailable, format!("the port: {error}"))
}

/// The ports of this computer.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemPorts;

impl Ports for SystemPorts {
    #[cfg(unix)]
    fn open(&self, name: &str, settings: &Settings) -> PackResult<Box<dyn Line>> {
        crate::unix::open(std::path::Path::new(name), settings)
            .map(|line| Box::new(line) as Box<dyn Line>)
    }

    #[cfg(not(unix))]
    fn open(&self, name: &str, _settings: &Settings) -> PackResult<Box<dyn Line>> {
        if !name.starts_with("COM") {
            return Err(PackError::new(ErrorCode::NotFound, "there is no such port").at("/port"));
        }
        Err(PackError::unsupported(
            "serial ports are not available on this system yet",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_full_names_of_serial_ports_pass() {
        for name in [
            "/dev/cu.usbserial-110",
            "/dev/tty.usbmodem1101",
            "/dev/ttyUSB0",
            "/dev/ttyACM12",
            "/dev/serial/by-id/usb-FTDI_FT232R_A1-if00-port0",
            "COM3",
        ] {
            assert!(check_name(name).is_ok(), "{name}");
        }
        for name in [
            "",
            "/dev/cu.",
            "/dev/cu.*",
            "/dev/ttyUSB",
            "/dev/ttyUSB*",
            "/dev/ttys003",
            "/dev/pts/3",
            "/dev/tty",
            "/dev/disk0",
            "/dev/cu.a/../disk0",
            "/dev/serial/by-id/../../sda",
            "/dev/serial/by-id/..",
            "ttyUSB0",
            "COM",
            "\\\\.\\COM3",
            "auto",
            "첫 번째 포트",
        ] {
            assert!(check_name(name).is_err(), "{name}");
        }
    }

    #[test]
    fn the_line_sets_the_highest_speed() {
        assert_eq!(Settings::default().bytes_per_second(), 960);
        let slow = Settings {
            baud: 300,
            parity: Parity::Even,
            stop_bits: 2,
            ..Settings::default()
        };
        assert_eq!(slow.bytes_per_second(), 25);
    }
}
