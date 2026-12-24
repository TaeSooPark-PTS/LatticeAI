//! Keys and the pointer through the compositor's input server.
//!
//! This is the only file that knows the library behind it. The compositor lets
//! go of everything when the connection ends.

use std::fs::File;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use lattice_harness_api::{HarnessError, HarnessResult};
use reis::ei;
use reis::event::{Connection, Device, DeviceCapability, EiEvent, Seat};

use crate::layout::Layout;

const NAME: &str = "Lattice AI";
const START: Duration = Duration::from_secs(5);
/// How long the devices may take to come back, as they do after a window
/// changes its size.
const RESUME: Duration = Duration::from_secs(1);
/// A wheel turns this far with one notch.
const NOTCH: i32 = 120;
const LARGEST_LAYOUT: u32 = 1 << 20;
const LOCK: u32 = 1 << 1;
/// Num Lock changes no letters.
const NUM: u32 = 1 << 4;

/// Where the shared window lies for the input server.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Area {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) scale: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Act {
    /// A place in the numbers of the input server.
    Move(f64, f64),
    Button(u32, bool),
    /// Notches to the right and downwards.
    Wheel(i32, i32),
    Key(u32, bool),
}

/// Keys that change what other keys do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Modifiers {
    held: u32,
    locked: u32,
    group: u32,
}

struct Own {
    device: Device,
    resumed: bool,
}

#[derive(Default)]
struct State {
    devices: Vec<Own>,
    modifiers: Modifiers,
    ended: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }
}

/// The connection to the input server of the compositor.
pub(crate) struct InputServer {
    connection: Connection,
    socket: UnixStream,
    shared: Arc<Shared>,
    turn: Mutex<u32>,
}

fn broken(what: impl std::fmt::Display) -> HarnessError {
    HarnessError::backend("input server", what.to_string(), true)
}

impl InputServer {
    /// Starts to listen and waits until a pointer and a keyboard are ready.
    pub(crate) fn open(connection: OwnedFd) -> HarnessResult<Self> {
        let socket = UnixStream::from(connection);
        let own = socket.try_clone().map_err(broken)?;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let (tell, told) = sync_channel(1);
        let listener = shared.clone();
        thread::Builder::new()
            .name("lattice-input".into())
            .spawn(move || {
                let started = ei::Context::new(own).map_err(broken).and_then(|context| {
                    context
                        .handshake_blocking(NAME, ei::handshake::ContextType::Sender)
                        .map_err(broken)
                });
                let (own, events) = match started {
                    Ok((connection, events)) => {
                        let _ = tell.send(Ok(connection.clone()));
                        (connection, events)
                    }
                    Err(error) => {
                        let _ = tell.send(Err(error));
                        return;
                    }
                };
                let mut reason = "the connection has ended".to_string();
                for event in events {
                    match event {
                        Ok(EiEvent::Disconnected(end)) => {
                            reason = end.explanation.unwrap_or(reason);
                            break;
                        }
                        Ok(event) => {
                            hear(&listener, event);
                            let _ = own.flush();
                        }
                        Err(error) => {
                            reason = error.to_string();
                            break;
                        }
                    }
                }
                listener.change(|state| {
                    state.devices.clear();
                    state.ended = Some(reason);
                });
            })
            .map_err(|error| HarnessError::internal(format!("start the input: {error}")))?;
        let connection = told.recv_timeout(START).map_err(|_| {
            let _ = socket.shutdown(Shutdown::Both);
            broken("no answer")
        })??;
        let server = Self {
            connection,
            socket,
            shared,
            turn: Mutex::new(0),
        };
        for needed in [
            DeviceCapability::Keyboard,
            DeviceCapability::PointerAbsolute,
        ] {
            server.device(START, |device| device.has_capability(needed))?;
        }
        Ok(server)
    }

    pub(crate) fn check(&self) -> HarnessResult<()> {
        match &self.shared.lock().ended {
            Some(reason) => Err(broken(reason)),
            None => Ok(()),
        }
    }

    /// Waits for a device that may send now.
    fn device(&self, limit: Duration, fits: impl Fn(&Device) -> bool) -> HarnessResult<Device> {
        let deadline = Instant::now() + limit;
        let mut state = self.shared.lock();
        loop {
            if let Some(reason) = &state.ended {
                return Err(broken(reason));
            }
            let ready = state
                .devices
                .iter()
                .find(|own| own.resumed && fits(&own.device));
            if let Some(own) = ready {
                return Ok(own.device.clone());
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| {
                    HarnessError::denied("input", "the desktop does not take this input now")
                })?;
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Finds where the shared window lies. No name means no pointing.
    pub(crate) fn area(&self, mapping: &str) -> HarnessResult<Area> {
        let device = self.device(RESUME, |device| region(device, mapping).is_some())?;
        region(&device, mapping).ok_or_else(|| broken("the window's area is gone"))
    }

    /// The layout of the keyboard. Refuses while a modifier changes the keys.
    pub(crate) fn layout(&self) -> HarnessResult<Layout> {
        let device = self.device(RESUME, |device| {
            device.has_capability(DeviceCapability::Keyboard) && device.keymap().is_some()
        })?;
        self.check_modifiers(LOCK)?;
        let group = self.shared.lock().modifiers.group as usize;
        device
            .keymap()
            .filter(|keymap| keymap.size <= LARGEST_LAYOUT)
            .and_then(|keymap| {
                let file = File::from(keymap.fd.try_clone().ok()?);
                let mut bytes = vec![0; keymap.size as usize];
                file.read_exact_at(&mut bytes, 0).ok()?;
                let end = bytes.iter().position(|byte| *byte == 0);
                bytes.truncate(end.unwrap_or(bytes.len()));
                Layout::read(&String::from_utf8(bytes).ok()?, group)
            })
            .ok_or_else(|| HarnessError::unsupported("the layout of this keyboard"))
    }

    /// Refuses while somebody holds a modifier or one of `locks` is on.
    pub(crate) fn check_modifiers(&self, locks: u32) -> HarnessResult<()> {
        let now = self.shared.lock().modifiers;
        if now.held & !NUM != 0 || now.locked & locks != 0 {
            return Err(HarnessError::denied(
                "input",
                "a modifier key such as Shift or Caps Lock is on",
            ));
        }
        Ok(())
    }

    /// Sends `acts` one after another. Each is an event of its own.
    pub(crate) fn send(&self, acts: &[Act], mapping: Option<&str>) -> HarnessResult<()> {
        let mut turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let mut rest = acts;
        while let Some(first) = rest.first() {
            let keys = matches!(first, Act::Key(..));
            let count = rest
                .iter()
                .take_while(|act| matches!(act, Act::Key(..)) == keys)
                .count();
            let (part, later) = rest.split_at(count);
            let device = self.device(RESUME, |device| match mapping {
                _ if keys => device.has_capability(DeviceCapability::Keyboard),
                Some(mapping) => region(device, mapping).is_some(),
                None => device.has_capability(DeviceCapability::Button),
            })?;
            *turn = turn.wrapping_add(1);
            device
                .device()
                .start_emulating(self.connection.serial(), *turn);
            let sent = part.iter().try_for_each(|act| {
                write(&device, *act)?;
                device.device().frame(self.connection.serial(), micros());
                self.connection.flush().map_err(broken)
            });
            device.device().stop_emulating(self.connection.serial());
            self.connection.flush().map_err(broken)?;
            sent?;
            rest = later;
        }
        self.check()
    }
}

impl Drop for InputServer {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

fn micros() -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the kernel only writes the time into `now`.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1_000
}

fn region(device: &Device, mapping: &str) -> Option<Area> {
    if !device.has_capability(DeviceCapability::PointerAbsolute) {
        return None;
    }
    let region = device
        .regions()
        .iter()
        .find(|region| region.mapping_id.as_deref() == Some(mapping))?;
    Some(Area {
        x: f64::from(region.x),
        y: f64::from(region.y),
        width: f64::from(region.width),
        height: f64::from(region.height),
        scale: f64::from(region.scale),
    })
}

fn bind(seat: &Seat) {
    seat.bind_capabilities(
        DeviceCapability::PointerAbsolute
            | DeviceCapability::Button
            | DeviceCapability::Scroll
            | DeviceCapability::Keyboard,
    );
}

fn hear(shared: &Shared, event: EiEvent) {
    match event {
        EiEvent::SeatAdded(added) => bind(&added.seat),
        EiEvent::DeviceAdded(added) => shared.change(|state| {
            state.devices.push(Own {
                device: added.device,
                resumed: false,
            });
        }),
        EiEvent::DeviceRemoved(removed) => shared.change(|state| {
            state.devices.retain(|own| own.device != removed.device);
        }),
        EiEvent::DeviceResumed(event) => set_resumed(shared, &event.device, true),
        EiEvent::DevicePaused(event) => set_resumed(shared, &event.device, false),
        EiEvent::KeyboardModifiers(event) => shared.change(|state| {
            state.modifiers = Modifiers {
                held: event.depressed | event.latched,
                locked: event.locked,
                group: event.group,
            };
        }),
        _ => {}
    }
}

fn set_resumed(shared: &Shared, device: &Device, resumed: bool) {
    shared.change(|state| {
        for own in &mut state.devices {
            if own.device == *device {
                own.resumed = resumed;
            }
        }
    });
}

fn missing(what: &str) -> HarnessError {
    HarnessError::unsupported(format!("{what} through the input server"))
}

fn write(device: &Device, act: Act) -> HarnessResult<()> {
    match act {
        Act::Move(x, y) => device
            .interface::<ei::PointerAbsolute>()
            .ok_or_else(|| missing("pointing"))?
            .motion_absolute(x as f32, y as f32),
        Act::Button(button, down) => {
            let state = if down {
                ei::button::ButtonState::Press
            } else {
                ei::button::ButtonState::Released
            };
            device
                .interface::<ei::Button>()
                .ok_or_else(|| missing("mouse buttons"))?
                .button(button, state);
        }
        Act::Wheel(right, down) => device
            .interface::<ei::Scroll>()
            .ok_or_else(|| missing("scrolling"))?
            .scroll_discrete(right * NOTCH, down * NOTCH),
        Act::Key(key, down) => {
            let state = if down {
                ei::keyboard::KeyState::Press
            } else {
                ei::keyboard::KeyState::Released
            };
            device
                .interface::<ei::Keyboard>()
                .ok_or_else(|| missing("keys"))?
                .key(key, state);
        }
    }
    Ok(())
}
