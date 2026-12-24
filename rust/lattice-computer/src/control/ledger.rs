//! The held-input ledger in memory shared with the input guard.

use std::ops::Deref;

use lattice_control_core::held::HeldInputLedger;
use lattice_harness_api::{HarnessError, HarnessResult};

/// A ledger both processes see. Dropping it only unmaps this side.
#[derive(Debug)]
pub struct SharedLedger {
    #[cfg(unix)]
    mapped: std::ptr::NonNull<HeldInputLedger>,
    #[cfg(not(unix))]
    private: HeldInputLedger,
}

// SAFETY: every field of the mapped ledger is an atomic, so references may be used from any thread.
#[cfg(unix)]
unsafe impl Send for SharedLedger {}
// SAFETY: every field of the mapped ledger is an atomic, so references may be shared between threads.
#[cfg(unix)]
unsafe impl Sync for SharedLedger {}

#[cfg(unix)]
static CREATED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

const SIZE: usize = std::mem::size_of::<HeldInputLedger>();

#[cfg(unix)]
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
        let file = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
        }
        .map_err(|error| HarnessError::internal(format!("create the input ledger: {error}")))?;
        let removed = std::fs::remove_file(&path);
        file.set_len(SIZE as u64)
            .and(removed)
            .map_err(|error| HarnessError::internal(format!("size the input ledger: {error}")))?;
        Ok((Self::map(&file)?, file))
    }

    /// Maps the ledger behind `file`.
    pub fn map(file: &std::fs::File) -> HarnessResult<Self> {
        use std::os::fd::AsRawFd;
        let length = file
            .metadata()
            .map_err(|error| HarnessError::internal(format!("read the input ledger: {error}")))?
            .len();
        if length != SIZE as u64 {
            return Err(HarnessError::invalid("the input ledger has another size"));
        }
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
            return Err(HarnessError::internal("the input ledger cannot be mapped"));
        }
        std::ptr::NonNull::new(address.cast())
            .map(|mapped| Self { mapped })
            .ok_or_else(|| HarnessError::internal("the input ledger mapped to nothing"))
    }
}

#[cfg(unix)]
impl Drop for SharedLedger {
    fn drop(&mut self) {
        // SAFETY: `mapped` came from mmap with this size and no reference outlives `self`.
        unsafe { libc::munmap(self.mapped.as_ptr().cast(), SIZE) };
    }
}

#[cfg(not(unix))]
impl SharedLedger {
    /// A ledger no guard can see, so no lease is ever judged healthy with it.
    pub fn create() -> HarnessResult<(Self, std::fs::File)> {
        let _ = SIZE;
        Err(HarnessError::unsupported(
            "the input guard on this platform",
        ))
    }

    pub fn map(_file: &std::fs::File) -> HarnessResult<Self> {
        Err(HarnessError::unsupported(
            "the input guard on this platform",
        ))
    }
}

impl Deref for SharedLedger {
    type Target = HeldInputLedger;

    fn deref(&self) -> &HeldInputLedger {
        #[cfg(unix)]
        // SAFETY: the mapping is aligned to a page, SIZE bytes long, lives as long as `self`, and every bit pattern of its atomics is valid.
        unsafe {
            self.mapped.as_ref()
        }
        #[cfg(not(unix))]
        &self.private
    }
}

#[cfg(all(test, unix))]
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
        let (_worker, file) = SharedLedger::create().expect("create");
        file.set_len(8).expect("shrink");
        assert!(SharedLedger::map(&file).is_err());
    }
}
