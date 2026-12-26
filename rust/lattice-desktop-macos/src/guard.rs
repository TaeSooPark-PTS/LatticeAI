//! What the input guard does with a button or key that was left down.

use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::held::{Gesture, GuardPlatform, HeldInput};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::cg_input::Poster;
use crate::{desktop, ffi};

const END_LIMIT: Duration = Duration::from_millis(500);
const DRAG_LIMIT: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(5);

/// The input devices of this session, seen from the guard program.
pub struct Hands {
    poster: Poster,
    dragging_before: bool,
}

fn dragging() -> Option<bool> {
    let windows = desktop::on_screen_windows().ok()?;
    Some(
        windows
            .iter()
            .any(|window| window.layer == ffi::WINDOW_LEVEL_DRAGGING),
    )
}

fn down(state: i32, input: &HeldInput) -> bool {
    match input.gesture {
        // SAFETY: the call takes two plain numbers and only reads input state.
        Gesture::Press | Gesture::Drag => unsafe {
            ffi::CGEventSourceButtonState(state, input.code)
        },
        Gesture::Key => u16::try_from(input.code)
            // SAFETY: the call takes two plain numbers and only reads input state.
            .is_ok_and(|key| unsafe { ffi::CGEventSourceKeyState(state, key) }),
    }
}

impl Hands {
    pub fn new() -> HarnessResult<Self> {
        let poster = Poster::new(crate::port::new_marker()?);
        if !poster.is_ready() {
            return Err(HarnessError::unsupported("a private event source"));
        }
        Ok(Self {
            poster,
            dragging_before: false,
        })
    }
}

impl GuardPlatform for Hands {
    fn end_worker(&mut self, pid: u32, start: u64) -> bool {
        lattice_sys::clock::end_process(pid, start, END_LIMIT)
    }

    fn is_down(&mut self, input: &HeldInput) -> bool {
        down(ffi::STATE_SESSION, input)
    }

    fn is_physically_down(&mut self, input: &HeldInput) -> bool {
        down(ffi::STATE_HARDWARE, input)
    }

    fn press_escape(&mut self) -> bool {
        self.dragging_before = dragging() == Some(true);
        self.poster.escape().is_ok()
    }

    fn drag_cancelled(&mut self, _input: &HeldInput) -> bool {
        let limit = Instant::now() + DRAG_LIMIT;
        while self.dragging_before && Instant::now() < limit {
            if dragging() == Some(false) {
                return true;
            }
            thread::sleep(POLL);
        }
        false
    }

    fn release(&mut self, input: &HeldInput) -> bool {
        self.poster
            .let_go(input.gesture, input.code, input.x, input.y)
            .is_ok()
            && !down(ffi::STATE_SESSION, input)
    }
}
