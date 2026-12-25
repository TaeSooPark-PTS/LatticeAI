//! Packs, as the application uses them.
//!
//! [`trust`] knows whose signature counts, [`secret`] holds the secrets of this installation,
//! [`native`] and `lattice-pluginhostd` run the code in a sandbox, [`records`] keeps what a pack
//! stores, and [`packs`] puts it together: install, agree, run, approve.
//!
//! Nothing here knows the graph, the model or the network. The application gives them as
//! [`services::Services`], which answers for one caller at a time.

pub mod approvals;
mod child;
mod doors;
pub mod native;
pub mod packs;
pub mod records;
pub mod runs;
pub mod screens;
pub mod secret;
pub mod services;
mod session;
pub mod trust;

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Replaces a file in one step. Only this user can read it.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let partial = path.with_extension(format!("{}.new", std::process::id()));
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)
}

/// Milliseconds since 1970.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| {
            u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
        })
}
