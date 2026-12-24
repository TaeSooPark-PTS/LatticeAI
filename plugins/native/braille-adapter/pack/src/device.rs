//! Opening one named display.

use std::time::Duration;

use hidapi::{HidApi, HidDevice, MAX_REPORT_DESCRIPTOR_SIZE};
use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

/// An open display.
pub trait Device {
    fn descriptor(&mut self) -> PackResult<Vec<u8>>;
    fn write(&mut self, report: &[u8]) -> PackResult<()>;
    /// Waits for one report. Nothing came when it is empty.
    fn read(&mut self, wait: Duration) -> PackResult<Vec<u8>>;
}

/// How displays are opened.
pub trait Devices {
    fn open(&self, path: &str) -> PackResult<Box<dyn Device>>;
}

/// Accepts only names of single HID devices.
pub fn check_path(path: &str) -> PackResult<()> {
    let number = |rest: &str| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit());
    let windows = path.to_ascii_lowercase();
    let known = path.strip_prefix("/dev/hidraw").is_some_and(number)
        || path.strip_prefix("DevSrvsID:").is_some_and(number)
        || windows.strip_prefix(r"\\?\hid#").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"#&_-{}.".contains(&byte))
        });
    if known {
        Ok(())
    } else {
        Err(PackError::invalid("this is not the name of a HID device").at("/device"))
    }
}

/// Displays of this computer.
#[derive(Debug, Default)]
pub struct SystemDevices;

struct Open(HidDevice);

fn lost(error: &hidapi::HidError) -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        format!("the display does not answer: {error}"),
    )
}

impl Devices for SystemDevices {
    fn open(&self, path: &str) -> PackResult<Box<dyn Device>> {
        let name = std::ffi::CString::new(path)
            .map_err(|_| PackError::invalid("this is not the name of a HID device"))?;
        // WHY: the library reads the names of attached devices here, but opens none of them.
        let api = HidApi::new().map_err(|error| lost(&error))?;
        let device = api.open_path(&name).map_err(|error| {
            PackError::new(
                ErrorCode::NotFound,
                format!("the display {path} could not be opened: {error}"),
            )
        })?;
        Ok(Box::new(Open(device)))
    }
}

impl Device for Open {
    fn descriptor(&mut self) -> PackResult<Vec<u8>> {
        let mut buffer = vec![0; MAX_REPORT_DESCRIPTOR_SIZE];
        let length = self.0.get_report_descriptor(&mut buffer);
        buffer.truncate(length.map_err(|error| lost(&error))?);
        Ok(buffer)
    }

    fn write(&mut self, report: &[u8]) -> PackResult<()> {
        self.0.write(report).map(drop).map_err(|error| lost(&error))
    }

    fn read(&mut self, wait: Duration) -> PackResult<Vec<u8>> {
        let mut buffer = vec![0; 4_097];
        let wait = i32::try_from(wait.as_millis()).unwrap_or(i32::MAX);
        let length = self.0.read_timeout(&mut buffer, wait);
        buffer.truncate(length.map_err(|error| lost(&error))?);
        Ok(buffer)
    }
}
