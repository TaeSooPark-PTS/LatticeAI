//! The newest text that was copied, unless the program that copied it marked it as private.

use std::thread;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use crate::{process, win, window};

/// Marks of password managers and clipboard tools. Being there is enough.
const PRIVATE: [PCWSTR; 3] = [
    w!("ExcludeClipboardContentFromMonitorProcessing"),
    w!("Clipboard Viewer Ignore"),
    w!("ClipboardViewerIgnore"),
];
/// Marks that hold a number, which is zero when the text must not be kept.
const ALLOWED: [PCWSTR; 2] = [
    w!("CanIncludeInClipboardHistory"),
    w!("CanUploadToCloudClipboard"),
];
/// A text that is longer is no note but a file, and is left alone.
const MOST_BYTES: usize = 4 * 1024 * 1024;
const TRIES: u32 = 5;

/// The clipboard that every program copies to.
#[derive(Debug, Default)]
pub struct Copies;

/// The open clipboard, which no other program can change meanwhile.
struct Opened;

impl Opened {
    fn new() -> Option<Self> {
        (0..TRIES).find_map(|attempt| {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(10));
            }
            // SAFETY: No window is given, and the clipboard is closed again when this value goes away.
            unsafe { OpenClipboard(None) }.ok().map(|()| Self)
        })
    }

    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: The clipboard is open, and it keeps the memory it hands out.
        let HANDLE(data) = unsafe { GetClipboardData(format) }.ok()?;
        let data = HGLOBAL(data);
        // SAFETY: The memory belongs to the open clipboard, and the lock is given back below.
        let (length, start) = unsafe { (GlobalSize(data), GlobalLock(data).cast::<u8>()) };
        if start.is_null() {
            return None;
        }
        let copy = (length <= MOST_BYTES)
            // SAFETY: The locked memory has this many bytes and stays while the clipboard is open.
            .then(|| unsafe { std::slice::from_raw_parts(start, length) }.to_vec());
        // SAFETY: It was locked above. The answer only tells whether another lock is left.
        let _ = unsafe { GlobalUnlock(data) };
        copy
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: This value exists only while the clipboard is open in this program.
        let _ = unsafe { CloseClipboard() };
    }
}

fn has(format: u32) -> bool {
    // SAFETY: The call takes a number and looks at nothing of this program.
    format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

fn named(name: PCWSTR) -> u32 {
    // SAFETY: The name is a constant that ends with a zero.
    unsafe { RegisterClipboardFormatW(name) }
}

impl Copies {
    /// Whether this program may look at copies at all.
    pub fn is_ready(&self) -> bool {
        self.change().is_some()
    }

    /// A number that grows with every copy.
    pub fn change(&self) -> Option<i64> {
        // SAFETY: The call takes nothing and gives a number.
        let count = unsafe { GetClipboardSequenceNumber() };
        // WHY: zero means that nothing was copied yet, or that this program may not look.
        (count != 0 || Opened::new().is_some()).then_some(i64::from(count))
    }

    /// The application in front, which is most likely the one that copied.
    pub fn front(&self) -> Option<String> {
        Some(process::app_id(window::front().ok()?.pid))
    }

    /// The copied text. The marks are looked at first, and a marked text is never read.
    pub fn text(&self) -> Option<String> {
        let open = Opened::new()?;
        if PRIVATE.into_iter().any(|name| has(named(name))) {
            return None;
        }
        let forbidden = ALLOWED.into_iter().map(named).any(|format| {
            // WHY: a mark that cannot be read counts as a no.
            has(format)
                && open
                    .bytes(format)
                    .is_none_or(|value| value.iter().all(|byte| *byte == 0))
        });
        let format = u32::from(CF_UNICODETEXT.0);
        if forbidden || !has(format) {
            return None;
        }
        let units: Vec<u16> = open
            .bytes(format)?
            .as_chunks()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        Some(win::text(&units))
    }
}
