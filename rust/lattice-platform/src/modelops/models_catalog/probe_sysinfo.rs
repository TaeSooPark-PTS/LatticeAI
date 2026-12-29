use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a command may take to name its version.
const PATIENCE: Duration = Duration::from_secs(3);

pub fn read_ram_bytes() -> Option<u64> {
    lattice_sys::total_memory_bytes()
}

pub fn parse_meminfo_total(text: &str) -> Option<u64> {
    lattice_sys::parse::meminfo(text).total
}

pub(super) fn disk_free_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let cstr = std::ffi::CString::new(path.to_string_lossy().as_bytes()).ok()?;
        let mut buf = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `cstr` is a live NUL-terminated path and `buf` is a writable `statvfs` the call fills on success.
        let rc = unsafe { libc::statvfs(cstr.as_ptr(), buf.as_mut_ptr()) };
        if rc != 0 {
            return None;
        }
        // SAFETY: `statvfs` returned 0, which guarantees it initialised the struct.
        let buf = unsafe { buf.assume_init() };
        #[allow(clippy::unnecessary_cast)]
        Some((buf.f_bavail as u64).saturating_mul(buf.f_frsize))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

pub(super) fn detect_package_manager() -> String {
    let known = [
        ("brew", "brew"),
        ("winget", "winget"),
        ("apt-get", "apt"),
        ("dnf", "dnf"),
        ("pacman", "pacman"),
    ];
    let found = commands_exist(&known.map(|(bin, _)| bin));
    let mut present = known.iter().zip(found).filter(|(_, there)| *there);
    present
        .next()
        .map_or("none", |((_, name), _)| name)
        .to_string()
}

/// Which of the commands this machine has. All are asked at the same time.
pub fn commands_exist(bins: &[&str]) -> Vec<bool> {
    std::thread::scope(|scope| {
        let asked: Vec<_> = bins
            .iter()
            .map(|bin| scope.spawn(move || starts(Command::new(bin).arg("--version"), PATIENCE)))
            .collect();
        asked
            .into_iter()
            .map(|answer| answer.join().unwrap_or(false))
            .collect()
    })
}

/// Whether a command starts and does not fail. One that is still busy after `patience` is ended,
/// and counts as present.
fn starts(command: &mut Command, patience: Duration) -> bool {
    let quiet = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = quiet.spawn() else {
        return false;
    };
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if began.elapsed() < patience => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) | Err(_) => break,
        }
    }
    if let Err(error) = child.kill().and_then(|()| child.wait()) {
        tracing::debug!(%error, "a command that does not answer could not be ended");
    }
    true
}

/// Whether this machine has a way to other networks. Choosing the way sends nothing.
pub(super) fn detect_internet() -> bool {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| socket.connect("1.1.1.1:443"))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_does_not_answer_is_ended_and_counts_as_present() {
        let mut slow = if cfg!(windows) {
            let mut ping = Command::new("ping");
            ping.args(["-n", "60", "127.0.0.1"]);
            ping
        } else {
            let mut sleep = Command::new("sleep");
            sleep.arg("60");
            sleep
        };
        let began = Instant::now();
        assert!(starts(&mut slow, Duration::from_millis(100)));
        assert!(began.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn only_commands_that_start_and_succeed_are_there() {
        let found = commands_exist(&["cargo", "no-such-command-of-lattice"]);
        assert_eq!(found, [true, false]);
        let mut fails = Command::new("cargo");
        assert!(!starts(fails.arg("--no-such-flag"), PATIENCE));
    }
}
