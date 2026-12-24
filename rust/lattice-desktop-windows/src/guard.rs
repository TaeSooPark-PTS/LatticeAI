//! What the input guard does with a button or key that was left down.

use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::held::{GuardPlatform, HeldInput};
use lattice_harness_api::HarnessResult;
use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO, GUI_INMOVESIZE};

use crate::input::{self, Poster};
use crate::watch::{self, WatchGuard};
use crate::{process, win};

const DRAG_LIMIT: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(5);

/// The input devices of this session, seen from the guard program.
pub struct Hands {
    poster: Poster,
    dragging_before: bool,
    _watch: WatchGuard,
}

impl Hands {
    pub fn new() -> HarnessResult<Self> {
        Ok(Self {
            poster: Poster::new(win::random_nonce()?),
            dragging_before: false,
            _watch: watch::listen(|_| {})?,
        })
    }
}

/// Whether the window in front follows the pointer, as it does while something
/// is dragged.
fn dragging() -> Option<bool> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is writable and states its size.
    unsafe { GetGUIThreadInfo(0, &mut info) }.ok()?;
    Some(!info.hwndCapture.is_invalid() || info.flags.contains(GUI_INMOVESIZE))
}

fn key(input: &HeldInput) -> Option<u16> {
    u16::try_from(input.code).ok()
}

impl GuardPlatform for Hands {
    fn end_worker(&mut self, pid: u32, start: u64) -> bool {
        process::end(pid, start)
    }

    fn is_down(&mut self, input: &HeldInput) -> bool {
        key(input).is_some_and(input::is_down)
    }

    fn is_physically_down(&mut self, input: &HeldInput) -> bool {
        key(input).is_some_and(watch::is_held_by_hand)
    }

    fn press_escape(&mut self) -> bool {
        self.dragging_before = dragging() == Some(true);
        self.poster.escape().is_ok()
    }

    fn drag_cancelled(&mut self, _: &HeldInput) -> bool {
        let deadline = Instant::now() + DRAG_LIMIT;
        while self.dragging_before && Instant::now() < deadline {
            if dragging() == Some(false) {
                return true;
            }
            thread::sleep(POLL);
        }
        false
    }

    fn release(&mut self, input: &HeldInput) -> bool {
        let Some(key) = key(input) else {
            return false;
        };
        let deadline = Instant::now() + DRAG_LIMIT;
        if self.poster.let_go(key).is_err() {
            return false;
        }
        while input::is_down(key) {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(POLL);
        }
        true
    }
}
