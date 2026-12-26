//! Boot identity, boot-relative time and process start times.

/// Identity of the running boot, different after every restart.
#[cfg(target_os = "linux")]
pub fn boot_id() -> Option<[u8; 16]> {
    uuid_bytes(&std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?)
}

/// Identity of the running boot, different after every restart.
#[cfg(target_os = "macos")]
pub fn boot_id() -> Option<[u8; 16]> {
    let mut buffer = [0u8; 64];
    let mut length = buffer.len();
    // SAFETY: the name is NUL-terminated, `buffer` has `length` writable bytes and nothing is written to the kernel.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    uuid_bytes(std::str::from_utf8(buffer.get(..length)?).ok()?)
}

/// Identity of the running boot, different after every restart.
#[cfg(windows)]
pub fn boot_id() -> Option<[u8; 16]> {
    /// Where Windows 10 and later show every process the number of the boot.
    const BOOT_NUMBER: usize = 0x7ffe_02c4;
    // SAFETY: Windows maps this page of shared kernel data readable at the same address into every process, and the number is an aligned u32.
    let number = unsafe { std::ptr::read_volatile(BOOT_NUMBER as *const u32) };
    windows_boot(number)
}

#[cfg(any(windows, test))]
fn windows_boot(number: u32) -> Option<[u8; 16]> {
    let mut id = *b"windows-boot\0\0\0\0";
    id[12..].copy_from_slice(&number.to_be_bytes());
    (number != 0).then_some(id)
}

/// Identity of the running boot, unknown on this platform.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn boot_id() -> Option<[u8; 16]> {
    None
}

/// Milliseconds since boot, sleep included.
#[cfg(unix)]
pub fn boot_ms() -> Option<u64> {
    #[cfg(target_os = "linux")]
    const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
    #[cfg(not(target_os = "linux"))]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a writable timespec and the clock id is a constant of this platform.
    if unsafe { libc::clock_gettime(CLOCK, &mut now) } != 0 {
        return None;
    }
    let seconds = u64::try_from(now.tv_sec).ok()?;
    let nanos = u64::try_from(now.tv_nsec).ok()?;
    seconds.checked_mul(1_000)?.checked_add(nanos / 1_000_000)
}

/// Milliseconds since boot, sleep included.
#[cfg(windows)]
pub fn boot_ms() -> Option<u64> {
    // SAFETY: the call takes nothing and cannot fail.
    Some(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() })
}

/// Milliseconds since boot, unknown on this platform.
#[cfg(not(any(unix, windows)))]
pub fn boot_ms() -> Option<u64> {
    None
}

/// Start time of a live process in units of this platform. Together with the
/// process id it tells a process from a later one that reuses the number.
#[cfg(target_os = "linux")]
pub fn process_started(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace();
    if fields.next()? == "Z" {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

/// Start time of a live process in units of this platform. Together with the
/// process id it tells a process from a later one that reuses the number.
#[cfg(target_os = "macos")]
pub fn process_started(pid: u32) -> Option<u64> {
    let info = bsd_info(pid)?;
    (info.pbi_status != libc::SZOMB)
        .then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// Start time of a live process in units of this platform. Together with the
/// process id it tells a process from a later one that reuses the number.
#[cfg(windows)]
pub fn process_started(pid: u32) -> Option<u64> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{FILETIME, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };
    const NEVER: FILETIME = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    // SAFETY: the call takes plain values and returns a handle or null.
    let raw = unsafe { OpenProcess(access, 0, pid) };
    if raw.is_null() {
        return None;
    }
    // SAFETY: the system just returned this handle and nothing else owns it.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let (mut created, mut ended, mut kernel, mut user) = (NEVER, NEVER, NEVER, NEVER);
    // SAFETY: the handle is open with both rights, and all four times are writable.
    let read = unsafe {
        WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT
            && GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut ended,
                &mut kernel,
                &mut user,
            ) != 0
    };
    read.then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Start time of a live process, unknown on this platform.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn process_started(_pid: u32) -> Option<u64> {
    None
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: u32) -> Option<libc::proc_bsdinfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` has exactly `size` writable bytes for the PROC_PIDTBSDINFO flavor.
    let read = unsafe {
        libc::proc_pidinfo(
            libc::c_int::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: the kernel filled the whole structure, whose fields accept any bit pattern.
    (read == size).then(|| unsafe { info.assume_init() })
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn uuid_bytes(text: &str) -> Option<[u8; 16]> {
    let digits: String = text
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(33)
        .collect();
    (digits.len() == 32)
        .then(|| u128::from_str_radix(&digits, 16).ok())
        .flatten()
        .map(u128::to_be_bytes)
}

/// Ends a process if it is still the one that began at `started`, and reports
/// whether it is gone.
#[cfg(unix)]
pub fn end_process(pid: u32, started: u64, limit: std::time::Duration) -> bool {
    let same = || process_started(pid) == Some(started);
    let Some(raw) = libc::pid_t::try_from(pid).ok().filter(|raw| *raw > 1) else {
        return false;
    };
    if !same() {
        return true;
    }
    // SAFETY: kill takes two integers, and the start time shows that the number still names the same process.
    unsafe { libc::kill(raw, libc::SIGKILL) };
    let deadline = std::time::Instant::now() + limit;
    while same() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_boot_identity_is_a_whole_uuid_or_nothing() {
        let id = uuid_bytes("0f0e0d0c-0b0a-0908-0706-050403020100\n").expect("uuid");
        assert_eq!(id[0], 0x0f);
        assert_eq!(id[15], 0);
        assert_eq!(uuid_bytes("0f0e"), None);
        assert_eq!(uuid_bytes(""), None);
    }

    #[test]
    fn each_windows_boot_has_an_identity_of_its_own() {
        assert_eq!(windows_boot(0), None);
        assert_ne!(windows_boot(7), windows_boot(8));
        assert_eq!(windows_boot(7), windows_boot(7));
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn this_process_has_a_boot_a_clock_and_a_start_time() {
        assert_eq!(boot_id(), boot_id());
        assert!(boot_id().is_some());
        let earlier = boot_ms().expect("clock");
        assert!(boot_ms().expect("clock") >= earlier);
        let own = std::process::id();
        assert!(process_started(own).is_some());
        assert_eq!(process_started(own), process_started(own));
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn a_process_that_ended_has_no_start_time() {
        let program = if cfg!(windows) { "whoami" } else { "true" };
        let mut child = std::process::Command::new(program)
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("spawn");
        let pid = child.id();
        child.wait().expect("wait");
        assert_eq!(process_started(pid), None);
    }
}
