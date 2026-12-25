//! A private folder that only exists in memory, for files that must never reach a disk.
//!
//! On Linux it lies in the shared memory file system and on macOS on a RAM disk of its own.
//! Elsewhere there is none.

use std::io;
use std::path::{Path, PathBuf};

const PREFIX: &str = "lattice-ram-";

/// The folder is removed when this is dropped, and a later start removes what a crash left.
#[derive(Debug)]
pub struct RamFolder {
    path: PathBuf,
    #[cfg(target_os = "macos")]
    disk: String,
}

impl RamFolder {
    /// Makes an empty folder that holds up to `bytes`, where the system lets that be set.
    pub fn create(bytes: u64) -> io::Result<Self> {
        let base = base()?;
        tidy(&base);
        let path = private_folder(&base)?;
        platform(&path, bytes).inspect_err(|_| {
            // WHY: the reason to give up is the one worth reporting.
            let _ = std::fs::remove_dir(&path);
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The bytes that still fit.
    pub fn free(&self) -> u64 {
        free(&self.path)
    }
}

/// The process that made a folder of ours.
fn owner(name: &str) -> Option<u32> {
    name.strip_prefix(PREFIX)?.split('-').next()?.parse().ok()
}

fn sweep(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let dead = owner(&entry.file_name().to_string_lossy()).is_some_and(|pid| !lives(pid));
        if dead {
            clear(&entry.path());
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn tidy(base: &Path) {
    sweep(base);
}

/// Removes what crashes left while the caller goes on. Only one program does it at a time.
#[cfg(target_os = "macos")]
fn tidy(base: &Path) {
    let base = base.to_path_buf();
    let work = move || {
        // WHY: programs that detach the same disks together block each other for minutes.
        let Ok(turn) = std::fs::File::create(base.join("lattice-ram.lock")) else {
            return;
        };
        if turn.try_lock().is_ok() {
            sweep(&base);
        }
    };
    // WHY: without a thread the disks stay until the next start, which harms nothing.
    let _ = std::thread::Builder::new()
        .name("ram-sweep".into())
        .spawn(work);
}

#[cfg(unix)]
fn private_folder(base: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    for attempt in 0..100 {
        let path = base.join(format!("{PREFIX}{}-{attempt}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
            Err(error) => return Err(error),
        }
    }
    Err(last)
}

#[cfg(unix)]
fn lives(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(unix)]
fn stats(path: &Path) -> io::Result<libc::statfs> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the path ends with a zero byte and `stats` has room for the answer.
    if unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so it filled `stats`.
    Ok(unsafe { stats.assume_init() })
}

#[cfg(unix)]
fn free(path: &Path) -> u64 {
    stats(path).map_or(0, |stats| {
        let block = u64::try_from(i128::from(stats.f_bsize)).unwrap_or(0);
        stats.f_bavail.saturating_mul(block)
    })
}

#[cfg(target_os = "linux")]
fn base() -> io::Result<PathBuf> {
    let path = PathBuf::from("/dev/shm");
    if stats(&path)?.f_type != libc::TMPFS_MAGIC {
        return Err(io::Error::other("/dev/shm is not in memory"));
    }
    Ok(path)
}

#[cfg(target_os = "linux")]
fn platform(path: &Path, _bytes: u64) -> io::Result<RamFolder> {
    Ok(RamFolder {
        path: path.to_path_buf(),
    })
}

#[cfg(target_os = "linux")]
fn clear(path: &Path) {
    // WHY: a folder of another account can't be removed, and that account sweeps its own.
    let _ = std::fs::remove_dir_all(path);
}

#[cfg(target_os = "linux")]
impl Drop for RamFolder {
    fn drop(&mut self) {
        clear(&self.path);
    }
}

#[cfg(target_os = "macos")]
fn base() -> io::Result<PathBuf> {
    Ok(std::env::temp_dir())
}

/// How long the disk service of the system may take for one request.
#[cfg(target_os = "macos")]
const LONGEST_ANSWER: std::time::Duration = std::time::Duration::from_secs(10);

/// What a short command prints. One that takes longer than `limit` is ended.
#[cfg(target_os = "macos")]
fn answer_of(
    command: &mut std::process::Command,
    limit: std::time::Duration,
) -> io::Result<std::process::Output> {
    use std::process::Stdio;
    let began = std::time::Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    while child.try_wait()?.is_none() {
        if began.elapsed() > limit {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the disk service of the system does not answer",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child.wait_with_output()
}

#[cfg(target_os = "macos")]
fn run(program: &str, args: &[&std::ffi::OsStr]) -> io::Result<String> {
    let output = answer_of(
        std::process::Command::new(program).args(args),
        LONGEST_ANSWER,
    )?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let said = String::from_utf8_lossy(&output.stderr);
        Err(io::Error::other(format!("{program}: {}", said.trim())))
    }
}

#[cfg(target_os = "macos")]
fn platform(path: &Path, bytes: u64) -> io::Result<RamFolder> {
    let image = format!("ram://{}", bytes.div_ceil(512));
    let attached = run(
        "/usr/bin/hdiutil",
        &["attach".as_ref(), "-nomount".as_ref(), image.as_ref()],
    )?;
    let disk = attached
        .split_whitespace()
        .next()
        .filter(|disk| disk.starts_with("/dev/disk"))
        .ok_or_else(|| io::Error::other("no RAM disk was made"))?
        .to_string();
    let folder = RamFolder {
        path: path.to_path_buf(),
        disk,
    };
    run(
        "/sbin/newfs_hfs",
        &["-M".as_ref(), "700".as_ref(), folder.disk.as_ref()],
    )?;
    let options = "nobrowse,nodev,nosuid,noexec";
    run(
        "/sbin/mount",
        &[
            "-t".as_ref(),
            "hfs".as_ref(),
            "-o".as_ref(),
            options.as_ref(),
            folder.disk.as_ref(),
            path.as_ref(),
        ],
    )?;
    Ok(folder)
}

/// The RAM disk mounted at `path`, and nothing where the folder lies on another disk.
#[cfg(target_os = "macos")]
fn disk_at(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let device = |path: &Path| std::fs::metadata(path).ok().map(|found| found.dev());
    if device(path)? == device(path.parent()?)? {
        return None;
    }
    let name = stats(path).ok()?.f_mntfromname;
    let bytes: Vec<u8> = name
        .iter()
        .map(|byte| byte.to_ne_bytes()[0])
        .take_while(|byte| *byte != 0)
        .collect();
    let name = String::from_utf8(bytes).ok()?;
    name.starts_with("/dev/disk").then_some(name)
}

#[cfg(target_os = "macos")]
fn detach(path: &Path, disk: &str) {
    // WHY: unmounting first is quick, while a detach that has to do it queues behind others.
    let _ = run("/sbin/umount", &["-f".as_ref(), path.as_ref()]);
    let _ = run(
        "/usr/bin/hdiutil",
        &["detach".as_ref(), "-force".as_ref(), disk.as_ref()],
    );
}

#[cfg(target_os = "macos")]
fn clear(path: &Path) {
    if let Some(disk) = disk_at(path) {
        detach(path, &disk);
    }
    // WHY: only an empty folder is left to remove, never what a disk still mounted there holds.
    let _ = std::fs::remove_dir(path);
}

#[cfg(target_os = "macos")]
impl Drop for RamFolder {
    fn drop(&mut self) {
        detach(&self.path, &self.disk);
        // WHY: only an empty folder is left to remove, never what a disk still mounted there holds.
        let _ = std::fs::remove_dir(&self.path);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod none {
    use super::*;

    pub(super) fn base() -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn platform(_path: &Path, _bytes: u64) -> io::Result<RamFolder> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn clear(_path: &Path) {}
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use none::{base, clear, platform};

#[cfg(not(unix))]
fn private_folder(_base: &Path) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(unix))]
fn lives(_pid: u32) -> bool {
    true
}

#[cfg(not(unix))]
fn free(_path: &Path) -> u64 {
    0
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_folder_is_private_and_goes_with_its_owner() {
        let folder = RamFolder::create(1 << 20).unwrap();
        let path = folder.path().to_path_buf();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(folder.free() > 0);
        std::fs::write(path.join("a"), b"x").unwrap();
        drop(folder);
        assert!(!path.exists());
    }

    #[test]
    fn what_a_dead_program_left_is_removed() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let left = Path::new("/dev/shm").join(format!("{PREFIX}{pid}-0"));
        std::fs::create_dir(&left).unwrap();
        std::fs::write(left.join("a"), b"x").unwrap();
        let folder = RamFolder::create(1 << 20).unwrap();
        assert!(!left.exists() && folder.path().exists());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_start_does_not_wait_for_the_sweep_and_takes_turns() {
        let base = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let left = base.path().join(format!("{PREFIX}{pid}-0"));
        std::fs::create_dir(&left).unwrap();
        let turn = std::fs::File::create(base.path().join("lattice-ram.lock")).unwrap();
        turn.lock().unwrap();
        tidy(base.path());
        std::thread::sleep(Duration::from_millis(300));
        assert!(left.exists(), "another program has its turn");
        turn.unlock().unwrap();
        let began = Instant::now();
        while left.exists() && began.elapsed() < Duration::from_secs(20) {
            tidy(base.path());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!left.exists());
    }

    #[test]
    fn a_command_that_hangs_is_ended() {
        let began = Instant::now();
        let limit = Duration::from_millis(100);
        let hangs = answer_of(std::process::Command::new("sleep").arg("30"), limit);
        assert_eq!(hangs.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(10));
        let says = answer_of(std::process::Command::new("echo").arg("x"), LONGEST_ANSWER).unwrap();
        assert_eq!(says.stdout, b"x\n");
    }

    #[test]
    fn the_disk_goes_with_its_owner() {
        let folder = RamFolder::create(4 << 20).unwrap();
        let path = folder.path().to_path_buf();
        std::fs::write(path.join("a"), b"x").unwrap();
        assert_eq!(disk_at(&path).as_ref(), Some(&folder.disk));
        assert_eq!(disk_at(&std::env::temp_dir().join("none")), None);
        drop(folder);
        assert!(!path.exists());
    }
}
