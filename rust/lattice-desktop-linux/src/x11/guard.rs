//! What the input guard does with a button or key that was left down.

use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::held::{Gesture, GuardPlatform, HeldInput};
use lattice_harness_api::HarnessResult;
use lattice_sys::clock;
use x11rb::protocol::xinput::{self, DeviceType, InputStateData};

use super::input::Poster;
use super::server::failed;
use super::watch::{self, Input, WatchGuard};
use crate::random;

const END_LIMIT: Duration = Duration::from_millis(500);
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
            poster: Poster::new(random::nonce()?)?,
            dragging_before: false,
            _watch: watch::listen(|_| {})?,
        })
    }

    /// Whether a real device says that it holds the input now.
    fn is_held_on_a_device(&self, input: Input) -> HarnessResult<bool> {
        const ALL: u16 = 0;
        let server = self.poster.server();
        let programs = watch::programs(server)?;
        let devices = xinput::xi_query_device(&server.x, ALL)
            .map_err(failed("read the input devices"))?
            .reply()
            .map_err(failed("read the input devices"))?;
        let real = devices.infos.iter().filter(|device| {
            matches!(
                device.type_,
                DeviceType::SLAVE_KEYBOARD | DeviceType::SLAVE_POINTER
            ) && !programs.contains(&device.deviceid)
        });
        for device in real {
            let Ok(id) = u8::try_from(device.deviceid) else {
                continue;
            };
            let state = xinput::query_device_state(&server.x, id)
                .map_err(failed("read the input devices"))?
                .reply()
                .map_err(failed("read the input devices"))?;
            let holds = state
                .classes
                .iter()
                .any(|class| match (&class.data, input) {
                    (InputStateData::Key(own), Input::Key(code)) => holds(&own.keys, code),
                    (InputStateData::Button(own), Input::Button(button)) => {
                        holds(&own.buttons, button)
                    }
                    _ => false,
                });
            if holds {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn holds(bits: &[u8], number: u32) -> bool {
    bits.get(number as usize / 8)
        .is_some_and(|byte| byte & (1 << (number % 8)) != 0)
}

fn input_of(held: &HeldInput) -> Input {
    match held.gesture {
        Gesture::Key => Input::Key(held.code),
        Gesture::Press | Gesture::Drag => Input::Button(held.code),
    }
}

impl GuardPlatform for Hands {
    fn end_worker(&mut self, pid: u32, start: u64) -> bool {
        clock::end_process(pid, start, END_LIMIT)
    }

    fn is_down(&mut self, input: &HeldInput) -> bool {
        self.poster.is_down(input_of(input)).unwrap_or(true)
    }

    fn is_physically_down(&mut self, input: &HeldInput) -> bool {
        let input = input_of(input);
        watch::is_held_by_hand(input) || self.is_held_on_a_device(input).unwrap_or(false)
    }

    fn press_escape(&mut self) -> bool {
        self.dragging_before = self.poster.is_dragging().unwrap_or(false);
        self.poster.escape().is_ok()
    }

    fn drag_cancelled(&mut self, _: &HeldInput) -> bool {
        let deadline = Instant::now() + DRAG_LIMIT;
        while self.dragging_before && Instant::now() < deadline {
            if self.poster.is_dragging().is_ok_and(|dragging| !dragging) {
                return true;
            }
            thread::sleep(POLL);
        }
        false
    }

    fn release(&mut self, held: &HeldInput) -> bool {
        let input = input_of(held);
        self.poster.let_go(input).is_ok()
            && self.poster.is_down(input).is_ok_and(|is_down| !is_down)
    }
}
