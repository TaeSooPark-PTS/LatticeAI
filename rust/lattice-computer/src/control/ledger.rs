//! The held-input ledger in memory shared with the input guard.

use std::ops::Deref;

use lattice_control_core::held::HeldInputLedger;
use lattice_harness_api::{HarnessError, HarnessResult};

/// A ledger both processes see. Dropping it only unmaps this side.
#[derive(Debug)]
pub struct SharedLedger {
    mapped: std::ptr::NonNull<HeldInputLedger>,
}

// SAFETY: every field of the mapped ledger is an atomic, so references may be used from any thread.
unsafe impl Send for SharedLedger {}
// SAFETY: every field of the mapped ledger is an atomic, so references may be shared between threads.
unsafe impl Sync for SharedLedger {}

static CREATED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

const SIZE: usize = std::mem::size_of::<HeldInputLedger>();

/// Opens a new file that only this user can read and that has no name for others.
#[cfg(unix)]
fn unnamed(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    std::fs::remove_file(path).map(|()| file)
}

/// Opens a new file that no other program can open and that ends with its last handle.
#[cfg(windows)]
fn unnamed(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(DELETE_ON_CLOSE)
        .open(path)
}

#[cfg(unix)]
mod system {
    use std::os::fd::AsRawFd;

    use super::{HeldInputLedger, SIZE};

    pub fn map(file: &std::fs::File) -> std::io::Result<*mut libc::c_void> {
        // SAFETY: the file is open, exactly SIZE bytes long and mapped shared at an address the kernel chooses.
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                SIZE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        Ok(address)
    }

    pub fn unmap(mapped: std::ptr::NonNull<HeldInputLedger>) {
        // SAFETY: `mapped` came from mmap with this size and no reference outlives its owner.
        unsafe { libc::munmap(mapped.as_ptr().cast(), SIZE) };
    }
}

#[cfg(windows)]
mod system {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE,
        MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
    };

    use super::{HeldInputLedger, SIZE};

    pub fn map(file: &std::fs::File) -> std::io::Result<*mut core::ffi::c_void> {
        let (none, name) = (std::ptr::null(), std::ptr::null());
        // SAFETY: the file is open and exactly SIZE bytes long; the mapping has no name.
        let raw =
            unsafe { CreateFileMappingW(file.as_raw_handle(), none, PAGE_READWRITE, 0, 0, name) };
        if raw.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: the system just returned this handle and nothing else owns it.
        let mapping = unsafe { OwnedHandle::from_raw_handle(raw) };
        let access = FILE_MAP_READ | FILE_MAP_WRITE;
        // SAFETY: the mapping is open with these rights and holds SIZE bytes; the view outlives its handle.
        let view = unsafe { MapViewOfFile(mapping.as_raw_handle(), access, 0, 0, SIZE) };
        if view.Value.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(view.Value)
    }

    pub fn unmap(mapped: std::ptr::NonNull<HeldInputLedger>) {
        let view = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: mapped.as_ptr().cast(),
        };
        // SAFETY: the view came from MapViewOfFile and no reference outlives its owner.
        unsafe { UnmapViewOfFile(view) };
    }
}

impl SharedLedger {
    /// Maps a new, unnamed ledger file. The returned file is what the guard
    /// inherits, so no other program can open it by name.
    pub fn create() -> HarnessResult<(Self, std::fs::File)> {
        let path = std::env::temp_dir().join(format!(
            "lattice-held-{}-{}-{}",
            std::process::id(),
            CREATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            lattice_sys::clock::boot_ms().unwrap_or_default()
        ));
        let file = unnamed(&path)
            .map_err(|error| HarnessError::internal(format!("create the input ledger: {error}")))?;
        file.set_len(SIZE as u64)
            .map_err(|error| HarnessError::internal(format!("size the input ledger: {error}")))?;
        Ok((Self::map(&file)?, file))
    }

    /// Maps the ledger behind `file`.
    pub fn map(file: &std::fs::File) -> HarnessResult<Self> {
        let length = file
            .metadata()
            .map_err(|error| HarnessError::internal(format!("read the input ledger: {error}")))?
            .len();
        if length != SIZE as u64 {
            return Err(HarnessError::invalid("the input ledger has another size"));
        }
        let address = system::map(file).map_err(|error| {
            HarnessError::internal(format!("the input ledger cannot be mapped: {error}"))
        })?;
        std::ptr::NonNull::new(address.cast())
            .map(|mapped| Self { mapped })
            .ok_or_else(|| HarnessError::internal("the input ledger mapped to nothing"))
    }
}

impl Drop for SharedLedger {
    fn drop(&mut self) {
        system::unmap(self.mapped);
    }
}

impl Deref for SharedLedger {
    type Target = HeldInputLedger;

    fn deref(&self) -> &HeldInputLedger {
        // SAFETY: the mapping is aligned to a page, SIZE bytes long, lives as long as `self`, and every bit pattern of its atomics is valid.
        unsafe { self.mapped.as_ref() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::held::Gesture;

    #[test]
    fn ledgers_made_at_the_same_moment_are_separate() {
        let made: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| (0..50).all(|_| SharedLedger::create().is_ok())))
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().expect("thread"))
                .collect()
        });
        assert_eq!(made, [true; 8]);
    }

    #[test]
    fn two_mappings_of_one_file_see_the_same_presses() {
        let (worker, file) = SharedLedger::create().expect("create");
        let guard = SharedLedger::map(&file).expect("map");
        worker.open_session([3; 16], 7, 9);
        assert!(guard.belongs_to([3; 16]));
        assert_eq!(guard.worker(), (7, 9));
        let slot = worker
            .intend(Gesture::Drag, 0, (4.0, 5.0), 1, 10, worker.abort_epoch())
            .expect("intend");
        worker.posted(slot).expect("posted");
        assert_eq!(guard.held(), worker.held());
        guard.raise_abort();
        assert!(worker
            .intend(Gesture::Drag, 0, (0.0, 0.0), 1, 11, 0)
            .is_err());
    }

    #[test]
    fn a_file_of_another_size_is_refused() {
        let (worker, file) = SharedLedger::create().expect("create");
        drop(worker);
        file.set_len(8).expect("shrink");
        assert!(SharedLedger::map(&file).is_err());
    }
}
