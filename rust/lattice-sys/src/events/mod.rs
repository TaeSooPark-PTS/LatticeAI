//! Power, thermal and memory-pressure notifications from the operating system.
//!
//! [`SystemEvents::wait`] blocks without a timer until the system reports a change. The caller then
//! reads the new state with [`crate::power`] or [`crate::memory`].

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::Source;
#[cfg(target_os = "macos")]
use macos::Source;
#[cfg(windows)]
use windows::Source;

/// What changed since the last wait. Both can be set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SystemChange {
    /// The power source, the energy saver or the temperature.
    pub power: bool,
    /// The system ran short of memory, or recovered.
    pub memory: bool,
}

impl SystemChange {
    pub fn any(self) -> bool {
        self.power || self.memory
    }
}

/// An open subscription to system notifications.
pub struct SystemEvents {
    source: Source,
}

impl SystemEvents {
    /// Subscribes, or returns `None` where the system offers no notification to this process.
    pub fn open() -> Option<Self> {
        Source::open().map(|source| Self { source })
    }

    /// Blocks until something changed. `None` means that the subscription ended.
    pub fn wait(&mut self) -> Option<SystemChange> {
        loop {
            let change = self.source.wait()?;
            if change.any() {
                return Some(change);
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
enum Source {}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl Source {
    fn open() -> Option<Self> {
        None
    }

    fn wait(&mut self) -> Option<SystemChange> {
        match *self {}
    }
}
