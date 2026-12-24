//! Listening to the input devices without being able to change them.
//!
//! The server names the device behind every event. What programs send comes
//! from devices of its own for that purpose, whoever sent it, so only events
//! that this process has just announced count as its own.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::chord::KeyChord;
use lattice_control_core::port::InputWatch;
use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::{HarnessError, HarnessResult};
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, XIEventMask};
use x11rb::protocol::xproto::AtomEnum;
use x11rb::protocol::Event;

use super::keymap::Keymap;
use super::server::{failed, Server};
use crate::keys;

const ALL_DEVICES: u16 = 0;
const ALL_MASTERS: u16 = 1;
const WHEEL: std::ops::RangeInclusive<u32> = 4..=7;
/// Events that this process sent and that never came by.
const LOST: Duration = Duration::from_secs(2);
const EVERY_EVENT: u32 = 0;

/// A key or a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Input {
    Key(u32),
    Button(u32),
    Touch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Down,
    Up,
    Wheel,
}

/// One input event other than a movement of the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub act: Act,
    pub input: Input,
    /// The marker of this process on its own input, and zero on any other.
    pub marker: i64,
    /// Whether a device made it, and not a program.
    pub hardware: bool,
}

type Handler = Arc<dyn Fn(Seen) + Send + Sync>;

struct Announced {
    input: Input,
    down: bool,
    marker: i64,
    at: Instant,
}

static HANDLERS: RwLock<Vec<(u64, Handler)>> = RwLock::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
static STARTING: Mutex<()> = Mutex::new(());
static RUNNING: AtomicBool = AtomicBool::new(false);
static ANNOUNCED: Mutex<VecDeque<Announced>> = Mutex::new(VecDeque::new());
static BY_HAND: Mutex<Option<HashSet<Input>>> = Mutex::new(None);
static KEYMAP: RwLock<Option<Keymap>> = RwLock::new(None);

/// Says which events this process is about to send, in their order.
pub(crate) fn announce(marker: i64, events: impl IntoIterator<Item = (Input, bool)>) {
    if !RUNNING.load(Ordering::SeqCst) {
        return;
    }
    let at = Instant::now();
    ANNOUNCED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(events.into_iter().map(|(input, down)| Announced {
            input,
            down,
            marker,
            at,
        }));
}

/// The marker of an event that a program sent.
fn claim(input: Input, down: bool) -> i64 {
    let mut announced = ANNOUNCED.lock().unwrap_or_else(PoisonError::into_inner);
    while announced.front().is_some_and(|own| own.at.elapsed() > LOST) {
        announced.pop_front();
    }
    match announced.front() {
        Some(own) if own.input == input && own.down == down => {
            let marker = own.marker;
            announced.pop_front();
            marker
        }
        _ => 0,
    }
}

fn tell(seen: Seen) {
    if seen.hardware {
        let mut held = BY_HAND.lock().unwrap_or_else(PoisonError::into_inner);
        let held = held.get_or_insert_default();
        match seen.act {
            Act::Down => drop(held.insert(seen.input)),
            Act::Up => drop(held.remove(&seen.input)),
            Act::Wheel => {}
        }
    }
    for (_, handler) in HANDLERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        handler(seen);
    }
}

/// Whether a real device holds this key or button down.
pub(crate) fn is_held_by_hand(input: Input) -> bool {
    BY_HAND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|held| held.contains(&input))
}

/// The devices through which programs send input.
pub(crate) fn programs(server: &Server) -> HarnessResult<HashSet<u16>> {
    let devices = xinput::xi_query_device(&server.x, ALL_DEVICES)
        .map_err(failed("list input devices"))?
        .reply()
        .map_err(failed("list input devices"))?;
    let name = server.atoms.XTEST_DEVICE;
    Ok(devices
        .infos
        .iter()
        .map(|device| device.deviceid)
        .filter(|id| {
            let any = AtomEnum::ANY.into();
            xinput::xi_get_property(&server.x, *id, false, name, any, 0, 1)
                .ok()
                .and_then(|asked| asked.reply().ok())
                .and_then(|found| {
                    found
                        .items
                        .as_data8()
                        .and_then(|data| data.first().copied())
                })
                == Some(1)
        })
        .collect())
}

fn listen_forever(server: &Server, ready: &mpsc::Sender<HarnessResult<()>>) -> HarnessResult<()> {
    let wanted = XIEventMask::RAW_KEY_PRESS
        | XIEventMask::RAW_KEY_RELEASE
        | XIEventMask::RAW_BUTTON_PRESS
        | XIEventMask::RAW_BUTTON_RELEASE
        | XIEventMask::RAW_TOUCH_BEGIN
        | XIEventMask::RAW_TOUCH_END;
    let masks = [
        xinput::EventMask {
            deviceid: ALL_MASTERS,
            mask: vec![wanted],
        },
        xinput::EventMask {
            deviceid: ALL_DEVICES,
            mask: vec![XIEventMask::HIERARCHY],
        },
    ];
    xinput::xi_select_events(&server.x, server.root, &masks)
        .map_err(failed("listen to the input devices"))?
        .check()
        .map_err(failed("listen to the input devices"))?;
    let remember = || {
        let map = Keymap::read(server).ok();
        *KEYMAP.write().unwrap_or_else(PoisonError::into_inner) = map;
    };
    remember();
    let mut programs = programs(server)?;
    RUNNING.store(true, Ordering::SeqCst);
    let _ = ready.send(Ok(()));
    loop {
        let event = server
            .x
            .wait_for_event()
            .map_err(failed("listen to the input devices"))?;
        let (act, input, source) = match &event {
            Event::XinputRawKeyPress(key) => (Act::Down, Input::Key(key.detail), key.sourceid),
            Event::XinputRawKeyRelease(key) => (Act::Up, Input::Key(key.detail), key.sourceid),
            Event::XinputRawButtonPress(button) => {
                (Act::Down, Input::Button(button.detail), button.sourceid)
            }
            Event::XinputRawButtonRelease(button) => {
                (Act::Up, Input::Button(button.detail), button.sourceid)
            }
            Event::XinputRawTouchBegin(touch) => (Act::Down, Input::Touch, touch.sourceid),
            Event::XinputRawTouchEnd(touch) => (Act::Up, Input::Touch, touch.sourceid),
            Event::XinputHierarchy(_) => {
                programs = self::programs(server)?;
                continue;
            }
            Event::MappingNotify(_) => {
                remember();
                continue;
            }
            _ => continue,
        };
        let hardware = !programs.contains(&source);
        let turns = matches!(input, Input::Button(number) if WHEEL.contains(&number));
        let marker = if hardware {
            0
        } else {
            claim(input, act == Act::Down)
        };
        tell(Seen {
            act: match act {
                Act::Down if turns => Act::Wheel,
                act => act,
            },
            input,
            marker,
            hardware,
        });
    }
}

fn start() -> HarnessResult<()> {
    let _one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    if RUNNING.load(Ordering::SeqCst) {
        return Ok(());
    }
    let (ready, started) = mpsc::channel();
    thread::Builder::new()
        .name("lattice-input-watch".into())
        .spawn(move || {
            let ended = Server::connect().and_then(|server| listen_forever(&server, &ready));
            RUNNING.store(false, Ordering::SeqCst);
            tell(Seen {
                act: Act::Down,
                input: Input::Key(EVERY_EVENT),
                marker: 0,
                hardware: true,
            });
            let _ = ready.send(ended);
        })
        .map_err(|error| HarnessError::internal(format!("spawn the input watch: {error}")))?;
    started
        .recv()
        .map_err(|_| HarnessError::internal("the input watch ended while starting"))?
}

/// Stops the handler when it goes away.
#[derive(Debug)]
pub struct WatchGuard(u64);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        HANDLERS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, _)| *id != self.0);
    }
}

/// Calls `handler` for every key, button and wheel event until the guard is
/// dropped.
pub fn listen(handler: impl Fn(Seen) + Send + Sync + 'static) -> HarnessResult<WatchGuard> {
    start()?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    HANDLERS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .push((id, Arc::new(handler)));
    Ok(WatchGuard(id))
}

/// The symbol a key gives without a modifier.
pub(crate) fn symbol(code: u32) -> Option<u32> {
    KEYMAP
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?
        .plain(u8::try_from(code).ok()?)
}

/// Engages `switch` when `chord` is pressed, whoever presses it.
pub fn register_hotkey(switch: AtomicKillSwitch, chord: KeyChord) -> HarnessResult<WatchGuard> {
    let held: Mutex<HashSet<u32>> = Mutex::new(HashSet::new());
    listen(move |seen| {
        let Input::Key(code) = seen.input else {
            return;
        };
        let Some(symbol) = symbol(code) else {
            return;
        };
        let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.act != Act::Down {
            held.remove(&symbol);
            return;
        }
        held.insert(symbol);
        if let Some(key) = keys::chord_code(symbol) {
            switch.on_key(&chord, key, keys::chord_flags(|key| held.contains(&key)));
        }
    })
}

/// Reports the marker of every press and turn of the wheel. Moving the pointer
/// or letting go is no sign that a person took over.
pub fn watch_person(watch: InputWatch) -> HarnessResult<WatchGuard> {
    listen(move |seen| {
        if seen.act != Act::Up {
            watch(seen.marker);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_announced_events_in_their_order_are_own() {
        let key = Input::Key(38);
        assert_eq!(claim(key, true), 0);
        RUNNING.store(true, Ordering::SeqCst);
        announce(7, [(key, true), (key, false), (Input::Button(1), true)]);
        assert_eq!(claim(Input::Key(39), true), 0);
        assert_eq!(claim(key, true), 7);
        assert_eq!(claim(key, true), 0);
        assert_eq!(claim(key, false), 7);
        assert_eq!(claim(Input::Button(1), true), 7);
        assert_eq!(claim(Input::Button(1), true), 0);
        RUNNING.store(false, Ordering::SeqCst);
        announce(7, [(key, true)]);
        assert_eq!(claim(key, true), 0);
    }
}
