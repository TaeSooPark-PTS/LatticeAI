//! What was copied last, for a person who turned that on.

use serde::Serialize;

/// Whether copies can be noticed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardAccess {
    Ready,
    /// The system does not let this program read copies without asking each time.
    Blocked,
    Unsupported,
}

/// The clipboard of the desktop.
pub trait Clipboard: Send + Sync {
    fn access(&self) -> ClipboardAccess;
    /// A number that grows with every copy.
    fn change(&self) -> Option<i64>;
    /// The application in front.
    fn front(&self) -> Option<String>;
    /// The copied text, or nothing when it is marked as private.
    fn text(&self) -> Option<String>;
    /// Called when the person turned the reading on.
    fn ask_again(&self) {}
}

/// A platform on which copies are not noticed.
pub struct NoClipboard;

impl Clipboard for NoClipboard {
    fn access(&self) -> ClipboardAccess {
        ClipboardAccess::Unsupported
    }

    fn change(&self) -> Option<i64> {
        None
    }

    fn front(&self) -> Option<String> {
        None
    }

    fn text(&self) -> Option<String> {
        None
    }
}

#[cfg(target_os = "macos")]
impl Clipboard for lattice_desktop_macos::pasteboard::Pasteboard {
    fn access(&self) -> ClipboardAccess {
        if self.allowed() {
            ClipboardAccess::Ready
        } else {
            ClipboardAccess::Blocked
        }
    }

    fn change(&self) -> Option<i64> {
        self.change()
    }

    fn front(&self) -> Option<String> {
        self.front()
    }

    fn text(&self) -> Option<String> {
        self.text()
    }

    fn ask_again(&self) {
        self.ask_again();
    }
}

#[cfg(target_os = "linux")]
use lattice_desktop_linux::clipboard::Copies;
#[cfg(windows)]
use lattice_desktop_windows::clipboard::Copies;

#[cfg(any(target_os = "linux", windows))]
impl Clipboard for Copies {
    fn access(&self) -> ClipboardAccess {
        if self.is_ready() {
            ClipboardAccess::Ready
        } else {
            ClipboardAccess::Unsupported
        }
    }

    fn change(&self) -> Option<i64> {
        self.change()
    }

    fn front(&self) -> Option<String> {
        self.front()
    }

    fn text(&self) -> Option<String> {
        self.text()
    }
}

/// The clipboard of this system. Nothing is read before its methods are called.
pub fn system() -> Box<dyn Clipboard> {
    #[cfg(target_os = "macos")]
    let clipboard = Box::new(lattice_desktop_macos::pasteboard::Pasteboard::general());
    #[cfg(any(target_os = "linux", windows))]
    let clipboard = Box::new(Copies::default());
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let clipboard = Box::new(NoClipboard);
    clipboard
}
