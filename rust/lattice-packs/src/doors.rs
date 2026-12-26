//! What a native pack reaches outside of its folders: devices and sockets of open programs.

use std::path::PathBuf;

use lattice_plugin_api::manifest::{Device, LocalApp, Manifest};
use serde_json::Value;

/// Fields of an input that can name a device.
const NAMED_IN: [&str; 2] = ["port", "device"];

/// The paths that one run needs. They are part of the sandbox, which cannot change later.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doors {
    pub devices: Vec<PathBuf>,
    pub sockets: Vec<PathBuf>,
}

impl Doors {
    /// Opens nothing that the manifest does not declare, and no device that the input does not name.
    pub fn of(manifest: &Manifest, input: &Value) -> Self {
        let Some(native) = &manifest.capabilities.native else {
            return Self::default();
        };
        let devices = NAMED_IN
            .iter()
            .filter(|_| native.devices.contains(&Device::Serial))
            .filter_map(|field| input.get(field).and_then(Value::as_str))
            .filter(|name| is_serial_port(name))
            .map(PathBuf::from)
            .filter(|path| path.exists())
            .collect();
        let sockets = native.apps.iter().filter_map(|app| socket(*app)).collect();
        Self { devices, sockets }
    }
}

/// True for the full name of a serial port. Terminals, disks and patterns are none.
fn is_serial_port(name: &str) -> bool {
    let after = |start: &str| name.strip_prefix(start);
    let named = [
        "/dev/cu.",
        "/dev/tty.",
        "/dev/serial/by-id/",
        "/dev/serial/by-path/",
    ]
    .into_iter()
    .filter_map(after)
    .any(|rest| {
        !rest.is_empty()
            && !rest.starts_with('.')
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-:+".contains(&byte))
    });
    let numbered = ["ttyUSB", "ttyACM", "ttyS", "ttyAMA", "rfcomm"]
        .into_iter()
        .filter_map(|kind| after("/dev/")?.strip_prefix(kind))
        .any(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()));
    name.len() <= 200 && (named || numbered)
}

/// Where the add-on of a program listens. Without its folder the program was never joined.
#[cfg(unix)]
fn socket(app: LocalApp) -> Option<PathBuf> {
    let user = lattice_ipc_proto::current_uid();
    let path = match app {
        LocalApp::Blender => PathBuf::from(format!("/tmp/lattice-blender-{user}/live.sock")),
    };
    path.parent()?.exists().then_some(path)
}

#[cfg(not(unix))]
fn socket(_app: LocalApp) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_full_names_of_serial_ports_are_devices() {
        for name in [
            "/dev/cu.usbserial-10",
            "/dev/ttyUSB0",
            "/dev/serial/by-id/usb-A_1:2",
        ] {
            assert!(is_serial_port(name), "{name}");
        }
        for name in [
            "/dev/cu.",
            "/dev/cu.*",
            "/dev/cu.a/../disk0",
            "/dev/ttys003",
            "/dev/ttyUSB",
            "/dev/disk0",
            "/dev/serial/by-id/..",
            "/etc/passwd",
        ] {
            assert!(!is_serial_port(name), "{name}");
        }
    }
}
