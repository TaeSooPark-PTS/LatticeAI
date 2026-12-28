//! Memory for keys: kept out of swap and crash dumps, and cleared when it is dropped.

use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use std::ptr::NonNull;

const PAGE: usize = 16 * 1024;

/// A page of its own that holds one secret.
pub struct SecretPage {
    start: NonNull<u8>,
    len: usize,
    layout: Layout,
    locked: bool,
}

// SAFETY: the page is owned by this value alone and reached only through its borrows.
unsafe impl Send for SecretPage {}
// SAFETY: shared borrows only read the page.
unsafe impl Sync for SecretPage {}

impl SecretPage {
    /// Copies `secret` into a locked page. The caller clears its own copy.
    pub fn new(secret: &[u8]) -> Self {
        match Self::try_new(secret) {
            Ok(page) => page,
            Err(_) => handle_alloc_error(Layout::new::<Self>()),
        }
    }

    fn layout(len: usize) -> Result<Layout, std::alloc::LayoutError> {
        Layout::from_size_align(len.max(1), PAGE).map(|layout| layout.pad_to_align())
    }

    /// Rejects sizes whose page-rounded allocation is not representable.
    pub fn try_new(secret: &[u8]) -> Result<Self, std::alloc::LayoutError> {
        let layout = Self::layout(secret.len())?;
        // SAFETY: the layout has a size of at least one page.
        let raw = unsafe { alloc_zeroed(layout) };
        let Some(start) = NonNull::new(raw) else {
            handle_alloc_error(layout)
        };
        let locked = lock(start, layout.size());
        // SAFETY: the page is at least `secret.len()` bytes long and does not overlap `secret`.
        unsafe { std::ptr::copy_nonoverlapping(secret.as_ptr(), start.as_ptr(), secret.len()) };
        Ok(Self {
            start,
            len: secret.len(),
            layout,
            locked,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the page holds `len` initialised bytes for as long as `self` lives.
        unsafe { std::slice::from_raw_parts(self.start.as_ptr(), self.len) }
    }

    /// Whether the operating system agreed to keep the page out of swap.
    pub fn is_locked(&self) -> bool {
        self.locked
    }
}

impl Drop for SecretPage {
    fn drop(&mut self) {
        for offset in 0..self.len {
            // SAFETY: every offset below `len` is inside the page this value owns.
            unsafe { self.start.as_ptr().add(offset).write_volatile(0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        if self.locked {
            unlock(self.start, self.layout.size());
        }
        // SAFETY: the page came from `alloc_zeroed` with this same layout.
        unsafe { dealloc(self.start.as_ptr(), self.layout) };
    }
}

impl std::fmt::Debug for SecretPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretPage(hidden)")
    }
}

#[cfg(unix)]
fn lock(start: NonNull<u8>, size: usize) -> bool {
    #[cfg(target_os = "linux")]
    // SAFETY: the range is page aligned and belongs to the caller; the advice changes no content.
    unsafe {
        libc::madvise(start.as_ptr().cast(), size, libc::MADV_DONTDUMP)
    };
    // SAFETY: the range is mapped memory that belongs to the caller.
    unsafe { libc::mlock(start.as_ptr().cast(), size) == 0 }
}

#[cfg(unix)]
fn unlock(start: NonNull<u8>, size: usize) {
    // SAFETY: the range was locked by `lock` and is still mapped.
    unsafe { libc::munlock(start.as_ptr().cast(), size) };
    #[cfg(target_os = "linux")]
    // SAFETY: the same range that `lock` advised; the allocator may use it for other data next.
    unsafe {
        libc::madvise(start.as_ptr().cast(), size, libc::MADV_DODUMP)
    };
}

#[cfg(windows)]
fn lock(start: NonNull<u8>, size: usize) -> bool {
    // SAFETY: the range is committed memory that belongs to the caller.
    unsafe { windows_sys::Win32::System::Memory::VirtualLock(start.as_ptr().cast(), size) != 0 }
}

#[cfg(windows)]
fn unlock(start: NonNull<u8>, size: usize) {
    // SAFETY: the range was locked by `lock` and is still committed.
    unsafe { windows_sys::Win32::System::Memory::VirtualUnlock(start.as_ptr().cast(), size) };
}

#[cfg(not(any(unix, windows)))]
fn lock(_start: NonNull<u8>, _size: usize) -> bool {
    false
}

#[cfg(not(any(unix, windows)))]
fn unlock(_start: NonNull<u8>, _size: usize) {}

/// Stops this process from writing its memory to a core file. Returns whether that is in force.
pub fn disable_core_dumps() -> bool {
    #[cfg(unix)]
    {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: the call reads one initialised structure and changes only this process.
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_sizes_are_checked_before_allocation() {
        assert_eq!(SecretPage::layout(0).unwrap().size(), PAGE);
        assert_eq!(SecretPage::layout(PAGE + 1).unwrap().size(), 2 * PAGE);
        assert!(SecretPage::layout(isize::MAX as usize).is_err());
        assert!(SecretPage::layout(usize::MAX).is_err());
    }

    #[test]
    fn a_page_keeps_what_it_was_given_and_never_prints_it() {
        let page = SecretPage::new(b"key material");
        assert_eq!(page.bytes(), b"key material");
        assert_eq!(format!("{page:?}"), "SecretPage(hidden)");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_locked_page_is_marked_as_kept_out_of_dumps() {
        let page = SecretPage::new(&[7; 32]);
        assert!(page.is_locked());
        let address = page.bytes().as_ptr() as usize;
        let maps = std::fs::read_to_string("/proc/self/smaps").unwrap();
        let mut inside = false;
        let flags = maps
            .lines()
            .find(|line| {
                if let Some((from, to)) = line
                    .split_whitespace()
                    .next()
                    .and_then(|range| range.split_once('-'))
                {
                    if let (Ok(from), Ok(to)) = (
                        usize::from_str_radix(from, 16),
                        usize::from_str_radix(to, 16),
                    ) {
                        inside = (from..to).contains(&address);
                    }
                }
                inside && line.starts_with("VmFlags:")
            })
            .unwrap();
        assert!(flags.contains(" lo") && flags.contains(" dd"), "{flags}");
    }
}
