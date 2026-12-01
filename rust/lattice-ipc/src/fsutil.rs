use lattice_harness_api::HarnessError;

pub const PRIVATE_FILE_MODE: u32 = 0o600;
pub const PRIVATE_DIR_MODE: u32 = 0o700;

pub fn storage(context: &str, error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Storage {
        detail: format!("{context}: {error}"),
    }
}

#[cfg(unix)]
#[path = "fsutil/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "fsutil/windows.rs"]
mod platform;

pub(crate) use platform::open_private_append;
pub use platform::{atomic_write, ensure_private_dir};
