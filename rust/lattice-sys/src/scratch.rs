//! Large working memory for a single measurement, given back to the system as soon as it is dropped.
//!
//! The macOS allocator keeps a large block that was freed and still counts it against the process,
//! so one measurement would hold its buffers for as long as the app runs.

use std::ops::{Deref, DerefMut};

/// A plain number for which every byte pattern, all zeroes included, is a valid value.
pub(crate) trait Number: Copy + Default + private::Sealed {}

mod private {
    pub trait Sealed {}
    impl Sealed for u8 {}
    impl Sealed for f64 {}
}

impl Number for u8 {}
impl Number for f64 {}

pub(crate) enum Scratch<T: Number> {
    #[cfg(unix)]
    Mapped(Mapped<T>),
    Pooled(Vec<T>),
}

impl<T: Number> Scratch<T> {
    /// `len` zeroes. Falls back to the allocator when the system refuses the mapping.
    pub(crate) fn zeroed(len: usize) -> Self {
        #[cfg(unix)]
        if let Some(mapped) = Mapped::new(len) {
            return Self::Mapped(mapped);
        }
        Self::Pooled(vec![T::default(); len])
    }

    pub(crate) fn filled(len: usize, value: T) -> Self {
        let mut scratch = Self::zeroed(len);
        scratch.fill(value);
        scratch
    }
}

impl<T: Number> Deref for Scratch<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            #[cfg(unix)]
            // SAFETY: the mapping holds `len` zeroed or written numbers for as long as `self` lives.
            Self::Mapped(mapped) => unsafe {
                std::slice::from_raw_parts(mapped.start.as_ptr(), mapped.len)
            },
            Self::Pooled(values) => values,
        }
    }
}

impl<T: Number> DerefMut for Scratch<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        match self {
            #[cfg(unix)]
            // SAFETY: as in `deref`, and the borrow of `self` is exclusive.
            Self::Mapped(mapped) => unsafe {
                std::slice::from_raw_parts_mut(mapped.start.as_ptr(), mapped.len)
            },
            Self::Pooled(values) => values,
        }
    }
}

#[cfg(unix)]
pub(crate) struct Mapped<T> {
    start: std::ptr::NonNull<T>,
    len: usize,
}

#[cfg(unix)]
impl<T: Number> Mapped<T> {
    fn new(len: usize) -> Option<Self> {
        let bytes = std::mem::size_of::<T>().checked_mul(len)?;
        if bytes == 0 || isize::try_from(bytes).is_err() {
            return None;
        }
        // SAFETY: a new private anonymous mapping of a checked size touches no existing memory.
        let start = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                bytes,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if start == libc::MAP_FAILED {
            return None;
        }
        std::ptr::NonNull::new(start.cast()).map(|start| Self { start, len })
    }
}

#[cfg(unix)]
impl<T> Drop for Mapped<T> {
    fn drop(&mut self) {
        // SAFETY: the range is the whole mapping this value made, and no borrow of it is left.
        unsafe {
            libc::munmap(
                self.start.as_ptr().cast(),
                self.len * std::mem::size_of::<T>(),
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_starts_empty_and_keeps_what_is_written() {
        let mut bytes = Scratch::<u8>::zeroed(100_000);
        assert_eq!(bytes.len(), 100_000);
        assert!(bytes.iter().all(|byte| *byte == 0));
        bytes[99_999] = 7;
        assert_eq!(bytes[99_999], 7);
        assert!(Scratch::filled(5_000, 2.0f64)
            .iter()
            .all(|value| *value == 2.0));
        assert!(Scratch::<f64>::zeroed(0).is_empty());
    }
}
