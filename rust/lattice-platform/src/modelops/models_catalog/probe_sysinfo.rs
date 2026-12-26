use std::path::Path;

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
    for (bin, name) in [
        ("brew", "brew"),
        ("winget", "winget"),
        ("apt-get", "apt"),
        ("dnf", "dnf"),
        ("pacman", "pacman"),
    ] {
        if command_exists(bin) {
            return name.to_string();
        }
    }
    "none".into()
}

pub fn command_exists(bin: &str) -> bool {
    std::process::Command::new(bin)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Whether this machine has a way to other networks. Choosing the way sends nothing.
pub(super) fn detect_internet() -> bool {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| socket.connect("1.1.1.1:443"))
        .is_ok()
}
