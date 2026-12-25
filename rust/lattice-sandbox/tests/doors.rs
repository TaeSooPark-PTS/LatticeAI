//! Sockets and devices are closed unless a room names them.
#![cfg(target_os = "macos")]

use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use lattice_sandbox::piped::{command, Room};

fn room(program: &str, place: &Path) -> Room {
    Room {
        program: program.into(),
        cwd: place.into(),
        read: vec![place.into()],
        file_size: 1024,
        ..Room::default()
    }
}

fn works(room: &Room, args: &[&str]) -> bool {
    let done = command(room)
        .unwrap()
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    done.status.success()
}

#[test]
fn a_socket_opens_only_for_the_room_that_names_it() {
    let place = tempfile::tempdir().unwrap();
    let other = tempfile::Builder::new()
        .prefix("s")
        .tempdir_in("/tmp")
        .unwrap();
    let path = other.path().join("live.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let reader = std::thread::spawn(move || {
        let mut heard = String::new();
        listener
            .accept()
            .unwrap()
            .0
            .read_to_string(&mut heard)
            .unwrap();
    });
    let args = ["-U", path.to_str().unwrap()];
    let mut room = room("/usr/bin/nc", place.path());
    assert!(!works(&room, &args));
    room.sockets = vec![other.path().join("other.sock")];
    assert!(!works(&room, &args));
    room.sockets = vec![path.clone()];
    assert!(works(&room, &args));
    reader.join().unwrap();
}

#[test]
fn a_device_opens_only_for_the_room_that_names_it() {
    let place = tempfile::tempdir().unwrap();
    let terminal = Terminal::open();
    let args = ["-f", terminal.path.to_str().unwrap(), "raw"];
    let mut room = room("/bin/stty", place.path());
    assert!(!works(&room, &args));
    room.devices = vec![terminal.path.clone()];
    assert!(works(&room, &args));
    room.devices = vec!["/dev/cu.\") (allow default".into()];
    assert!(command(&room).is_err());
}

struct Terminal {
    _master: std::fs::File,
    _slave: std::fs::File,
    path: PathBuf,
}

impl Terminal {
    fn open() -> Self {
        use std::os::fd::FromRawFd;
        let (mut master, mut slave, mut name) = (0, 0, [0; 128]);
        // SAFETY: both descriptors and the name are valid for writes, and `name` is longer than any path of a terminal.
        let opened = unsafe {
            libc::openpty(
                &raw mut master,
                &raw mut slave,
                name.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        // SAFETY: `openpty` ended the name with a zero.
        let path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
        let path = PathBuf::from(path.to_str().unwrap());
        // SAFETY: both descriptors were just opened and belong to nobody else.
        let (master, slave) = unsafe {
            (
                std::fs::File::from_raw_fd(master),
                std::fs::File::from_raw_fd(slave),
            )
        };
        Self {
            _master: master,
            _slave: slave,
            path,
        }
    }
}
