//! Mouse and keyboard, sent through the test extension of the X server.

use std::cell::{Cell, RefCell};
use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::chord;
use lattice_control_core::grab::sensitive_app;
use lattice_control_core::held::Gesture;
use lattice_control_core::port::Holds;
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint, MouseButton};
use lattice_harness_api::{HarnessError, HarnessResult};
use x11rb::connection::Connection;
use x11rb::protocol::screensaver;
use x11rb::protocol::xproto::{
    self, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt, EventMask, Keycode,
};
use x11rb::protocol::xtest;
use x11rb::protocol::Event;

use super::display;
use super::keymap::{Keymap, Neutral, Typing};
use super::server::{failed, Server};
use super::watch::{self, Input};
use super::window::Seen;
use crate::atspi::ElementCache;
use crate::geometry::{self, Pixel};
use crate::keys::{self, Strokes};
use crate::{process, random};

const DRAG_STEPS: i64 = 12;
const STEP_DELAY: Duration = Duration::from_millis(8);
const LANDING: Duration = Duration::from_millis(50);
const POLL: Duration = Duration::from_millis(2);
/// How long a program may take to look at keys that are only lent.
const READING: Duration = Duration::from_millis(500);
/// The wait for a program that does not answer at all.
const SILENT: Duration = Duration::from_millis(150);
const TOLERANCE: i64 = 1;
const CHUNK: usize = 20;
const NOWHERE: LogicalPoint = LogicalPoint { x: 0.0, y: 0.0 };

const LEFT: u8 = 1;
const MIDDLE: u8 = 2;
const RIGHT: u8 = 3;
const WHEEL_UP: u8 = 4;
const WHEEL_DOWN: u8 = 5;
const WHEEL_LEFT: u8 = 6;
const WHEEL_RIGHT: u8 = 7;

const RETURN: u32 = 0xff0d;
const TAB: u32 = 0xff09;

pub(crate) fn stopped(reason: &str) -> HarnessError {
    HarnessError::denied("input", reason)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fake {
    Move(Pixel),
    Button(u8, bool),
    Key(Keycode, bool),
}

/// Sends input that the watch of this process knows as its own.
pub(crate) struct Poster {
    server: Server,
    marker: i64,
}

impl Poster {
    pub(crate) fn new(marker: i64) -> HarnessResult<Self> {
        let server = Server::connect()?;
        let heard = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
        server
            .x
            .change_window_attributes(server.root, &heard)
            .map_err(failed("listen for answers"))?;
        Ok(Self { server, marker })
    }

    /// Sends everything at once, so nothing of the person gets in between.
    fn send(&self, events: &[Fake]) -> HarnessResult<()> {
        watch::announce(
            self.marker,
            events.iter().filter_map(|event| match *event {
                Fake::Move(_) => None,
                Fake::Button(button, down) => Some((Input::Button(u32::from(button)), down)),
                Fake::Key(code, down) => Some((Input::Key(u32::from(code)), down)),
            }),
        );
        for event in events {
            let (kind, detail, at) = match *event {
                Fake::Move(at) => (xproto::MOTION_NOTIFY_EVENT, 0, at),
                Fake::Button(button, true) => (xproto::BUTTON_PRESS_EVENT, button, ZERO),
                Fake::Button(button, false) => (xproto::BUTTON_RELEASE_EVENT, button, ZERO),
                Fake::Key(code, true) => (xproto::KEY_PRESS_EVENT, code, ZERO),
                Fake::Key(code, false) => (xproto::KEY_RELEASE_EVENT, code, ZERO),
            };
            let (x, y) = (at.x as i16, at.y as i16);
            xtest::fake_input(&self.server.x, kind, detail, 0, self.server.root, x, y, 0)
                .map_err(failed("send input"))?;
        }
        self.server.settle()
    }

    /// Moves the pointer and makes sure that it arrived.
    fn move_to(&self, at: Pixel) -> HarnessResult<()> {
        self.send(&[Fake::Move(at)])?;
        let deadline = Instant::now() + LANDING;
        loop {
            let found = self.pointer()?;
            if (found.x - at.x).abs() <= TOLERANCE && (found.y - at.y).abs() <= TOLERANCE {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(HarnessError::tool(
                    "input_inject",
                    format!(
                        "the pointer stands at ({}, {}) and not at ({}, {})",
                        found.x, found.y, at.x, at.y
                    ),
                    true,
                ));
            }
            thread::sleep(POLL);
        }
    }

    fn pointer(&self) -> HarnessResult<Pixel> {
        self.server
            .x
            .query_pointer(self.server.root)
            .map_err(failed("find the pointer"))?
            .reply()
            .map(|found| Pixel {
                x: i64::from(found.root_x),
                y: i64::from(found.root_y),
            })
            .map_err(failed("find the pointer"))
    }

    /// What each physical button does, in the order of the buttons.
    fn buttons(&self) -> HarnessResult<Vec<u8>> {
        self.server
            .x
            .get_pointer_mapping()
            .map_err(failed("read the mouse buttons"))?
            .reply()
            .map(|reply| reply.map)
            .map_err(failed("read the mouse buttons"))
    }

    /// The physical button that acts as `wanted`.
    fn button(&self, wanted: u8) -> HarnessResult<u8> {
        physical(&self.buttons()?, wanted)
    }

    /// Whether the session sees a key or a physical button as down.
    pub(crate) fn is_down(&self, input: Input) -> HarnessResult<bool> {
        match input {
            Input::Key(code) => {
                let keys = self.keys_down()?;
                Ok(is_set(&keys, code))
            }
            Input::Button(button) => {
                let map = self.buttons()?;
                let acts_as = map
                    .get((button as usize).wrapping_sub(1))
                    .copied()
                    .unwrap_or(0);
                Ok(self.buttons_down()? & 0x80u16.checked_shl(acts_as.into()).unwrap_or(0) != 0)
            }
            Input::Touch => Ok(false),
        }
    }

    fn keys_down(&self) -> HarnessResult<[u8; 32]> {
        self.server
            .x
            .query_keymap()
            .map_err(failed("read the keys"))?
            .reply()
            .map(|reply| reply.keys)
            .map_err(failed("read the keys"))
    }

    fn buttons_down(&self) -> HarnessResult<u16> {
        const ALL: u16 = 0x1f00;
        self.server
            .x
            .query_pointer(self.server.root)
            .map_err(failed("read the mouse buttons"))?
            .reply()
            .map(|found| u16::from(found.mask) & ALL)
            .map_err(failed("read the mouse buttons"))
    }

    fn is_anything_held(&self) -> HarnessResult<bool> {
        Ok(self.buttons_down()? != 0 || self.keys_down()?.iter().any(|keys| *keys != 0))
    }

    pub(crate) fn escape(&self) -> HarnessResult<()> {
        let escape = keys::Key {
            symbol: keys::ESCAPE,
            evdev: 1,
        };
        let code = Keymap::read(&self.server)?.code(escape)?;
        self.send(&[Fake::Key(code, true), Fake::Key(code, false)])
    }

    /// Lets go of a button or key where the pointer stands.
    pub(crate) fn let_go(&self, input: Input) -> HarnessResult<()> {
        let number = |code| u8::try_from(code).map_err(|_| HarnessError::invalid("no such input"));
        let up = match input {
            Input::Key(code) => Fake::Key(number(code)?, false),
            Input::Button(button) => Fake::Button(number(button)?, false),
            Input::Touch => return Ok(()),
        };
        self.send(&[up])
    }

    /// Whether some program is being offered what is dragged.
    pub(crate) fn is_dragging(&self) -> HarnessResult<bool> {
        self.server
            .x
            .get_selection_owner(self.server.atoms.XdndSelection)
            .map_err(failed("look for a drag"))?
            .reply()
            .map(|reply| reply.owner != 0)
            .map_err(failed("look for a drag"))
    }

    pub(crate) fn server(&self) -> &Server {
        &self.server
    }

    /// The window in front, if this process may act on it.
    fn target(&self) -> HarnessResult<Seen> {
        let front = self.server.front()?;
        process::check_rights(front.pid)?;
        if sensitive_app(&process::app_id(front.pid)) {
            return Err(stopped(
                "the window in front belongs to a sensitive application",
            ));
        }
        if self.server.is_covered(front)? {
            return Err(stopped("another application covers the window in front"));
        }
        Ok(front)
    }

    fn check_owner(&self, at: Pixel) -> HarnessResult<()> {
        let front = self.target()?;
        let hit = self.server.topmost_at(at)?;
        if hit.pid == front.pid {
            Ok(())
        } else {
            Err(stopped("another application covers the target"))
        }
    }

    fn is_locked(&self) -> bool {
        if !self.server.has(screensaver::X11_EXTENSION_NAME) {
            return false;
        }
        screensaver::query_info(&self.server.x, self.server.root)
            .ok()
            .and_then(|asked| asked.reply().ok())
            .is_some_and(|info| info.state == u8::from(screensaver::State::ON))
    }

    /// Waits until the program of `window` has looked at everything sent so
    /// far. Programs answer this question in the order of their events.
    fn wait_until_read(&self, window: u32) {
        while let Ok(Some(_)) = self.server.x.poll_for_event() {}
        let atoms = &self.server.atoms;
        let nonce = random::nonce().unwrap_or(1) as u32;
        let data = [atoms._NET_WM_PING, nonce, window, 0, 0];
        let ask = ClientMessageEvent::new(32, window, atoms.WM_PROTOCOLS, data);
        let sent = self
            .server
            .x
            .send_event(false, window, EventMask::NO_EVENT, ask)
            .is_ok()
            && self.server.x.flush().is_ok();
        let answers = sent && self.answers_pings(window);
        let deadline = Instant::now() + if answers { READING } else { SILENT };
        while Instant::now() < deadline {
            match self.server.x.poll_for_event() {
                Ok(Some(Event::ClientMessage(reply)))
                    if reply.type_ == atoms.WM_PROTOCOLS
                        && reply.data.as_data32()[..3] == data[..3] =>
                {
                    return;
                }
                Ok(Some(_)) => {}
                _ => thread::sleep(POLL),
            }
        }
    }

    fn answers_pings(&self, window: u32) -> bool {
        let atoms = &self.server.atoms;
        self.server
            .x
            .get_property(
                false,
                window,
                atoms.WM_PROTOCOLS,
                xproto::AtomEnum::ATOM,
                0,
                32,
            )
            .ok()
            .and_then(|asked| asked.reply().ok())
            .is_some_and(|found| {
                found
                    .value32()
                    .is_some_and(|mut names| names.any(|name| name == atoms._NET_WM_PING))
            })
    }
}

const ZERO: Pixel = Pixel { x: 0, y: 0 };

fn is_set(bits: &[u8; 32], number: u32) -> bool {
    bits.get(number as usize / 8)
        .is_some_and(|byte| byte & (1 << (number % 8)) != 0)
}

/// Finds the button behind an action. A mouse for the left hand exchanges two.
fn physical(map: &[u8], wanted: u8) -> HarnessResult<u8> {
    map.iter()
        .position(|acts_as| *acts_as == wanted)
        .and_then(|index| u8::try_from(index + 1).ok())
        .ok_or_else(|| HarnessError::unsupported(format!("mouse button {wanted} on this screen")))
}

fn press(strokes: &[Keycode], key: Keycode) -> Vec<Fake> {
    let down = strokes.iter().map(|code| Fake::Key(*code, true));
    let up = strokes.iter().rev().map(|code| Fake::Key(*code, false));
    down.chain([Fake::Key(key, true), Fake::Key(key, false)])
        .chain(up)
        .collect()
}

fn click(
    poster: &Poster,
    holds: &Holds<'_>,
    check: impl Fn() -> HarnessResult<()>,
    at: Pixel,
    (button, count): (MouseButton, u8),
) -> HarnessResult<()> {
    let button = poster.button(match button {
        MouseButton::Left => LEFT,
        MouseButton::Middle => MIDDLE,
        MouseButton::Right => RIGHT,
    })?;
    for _ in 0..count {
        poster.move_to(at)?;
        poster.check_owner(at)?;
        check()?;
        holds
            .press(Gesture::Press, u32::from(button), at.point(), || {
                poster.send(&[
                    Fake::Move(at),
                    Fake::Button(button, true),
                    Fake::Button(button, false),
                ])
            })?
            .release(|| {});
    }
    Ok(())
}

fn drag(
    poster: &Poster,
    holds: &Holds<'_>,
    check: impl Fn() -> HarnessResult<()>,
    (from, to): (Pixel, Pixel),
) -> HarnessResult<()> {
    let button = poster.button(LEFT)?;
    poster.move_to(from)?;
    poster.check_owner(from)?;
    poster.check_owner(to)?;
    check()?;
    let last = Cell::new(from);
    let held = RefCell::new(Some(holds.press(
        Gesture::Drag,
        u32::from(button),
        from.point(),
        || poster.send(&[Fake::Move(from), Fake::Button(button, true)]),
    )?));
    let let_go = || {
        if let Some(held) = held.borrow_mut().take() {
            held.release(|| {
                let _ = poster.send(&[Fake::Button(button, false)]);
            });
        }
    };
    let result = (|| {
        for step in 1..=DRAG_STEPS {
            check()?;
            let part = |from: i64, to: i64| from + (to - from) * step / DRAG_STEPS;
            last.set(Pixel {
                x: part(from.x, to.x),
                y: part(from.y, to.y),
            });
            if let Some(held) = held.borrow().as_ref() {
                held.beat(last.get().point());
            }
            poster.move_to(last.get())?;
            thread::sleep(STEP_DELAY);
        }
        poster.check_owner(to)?;
        check()?;
        let_go();
        Ok(())
    })();
    if result.is_err() {
        if !holds.aborted() {
            let _ = poster.escape();
            thread::sleep(STEP_DELAY);
            let _ = poster.send(&[Fake::Move(from)]);
        }
        let_go();
    }
    result
}

fn scroll(poster: &Poster, dx: i32, dy: i32) -> HarnessResult<()> {
    let turns = [
        (dy, if dy > 0 { WHEEL_UP } else { WHEEL_DOWN }),
        (dx, if dx > 0 { WHEEL_LEFT } else { WHEEL_RIGHT }),
    ];
    let mut events = Vec::new();
    for (lines, wheel) in turns {
        for _ in 0..keys::notches(lines) {
            let wheel = poster.button(wheel)?;
            events.extend([Fake::Button(wheel, true), Fake::Button(wheel, false)]);
        }
    }
    poster.send(&events)
}

/// The key symbols of a text. Line ends and tabs are keys and no characters.
fn symbols(text: &str) -> HarnessResult<Vec<u32>> {
    text.replace("\r\n", "\n")
        .chars()
        .map(|character| match character {
            '\n' | '\r' => Ok(RETURN),
            '\t' => Ok(TAB),
            other if other.is_control() => {
                Err(HarnessError::invalid("a control character in the text"))
            }
            other => Ok(keys::symbol_of(other)),
        })
        .collect()
}

fn type_text(
    poster: &Poster,
    cache: &ElementCache,
    holds: &Holds<'_>,
    check: impl Fn() -> HarnessResult<()>,
    text: &str,
) -> HarnessResult<()> {
    let symbols = symbols(text)?;
    let front = poster.target()?;
    if cache.fill_focused(front.pid, text)? {
        return Ok(());
    }
    let server = poster.server();
    let _neutral = Neutral::hold(server)?;
    let shift = Keymap::read(server)?.code(keys::SHIFT)?;
    let mut typing = Typing::new(server)?;
    if typing.room() == 0 && symbols.iter().any(|symbol| typing.needs_key(*symbol)) {
        return Err(HarnessError::unsupported(
            "typing characters that this keyboard has no key for",
        ));
    }
    let modifiers = [shift];
    let result = (|| {
        for chunk in symbols.chunks(CHUNK.min(typing.room().max(1))) {
            check()?;
            if poster.target()? != front {
                return Err(stopped("another window came to the front"));
            }
            if typing.has_borrowed() {
                poster.wait_until_read(front.window);
            }
            let keys = typing.keys(chunk)?;
            let first = keys.first().map_or(0, |(code, _)| u32::from(*code));
            let events: Vec<Fake> = keys
                .into_iter()
                .flat_map(|(code, shifted)| press(&modifiers[usize::from(!shifted)..], code))
                .collect();
            holds
                .press(Gesture::Key, first, NOWHERE, || poster.send(&events))?
                .release(|| {});
            thread::sleep(POLL);
        }
        Ok(())
    })();
    poster.wait_until_read(front.window);
    drop(typing);
    result?;
    check()?;
    cache.check_typed(front.pid, text)
}

fn press_chord(
    poster: &Poster,
    holds: &Holds<'_>,
    check: impl Fn() -> HarnessResult<()>,
    strokes: &Strokes,
) -> HarnessResult<()> {
    poster.target()?;
    let map = Keymap::read(poster.server())?;
    let modifiers = strokes
        .modifiers
        .iter()
        .map(|key| map.code(*key))
        .collect::<HarnessResult<Vec<_>>>()?;
    let key = map.code(strokes.key)?;
    let _neutral = Neutral::hold(poster.server())?;
    check()?;
    holds
        .press(Gesture::Key, u32::from(key), NOWHERE, || {
            poster.send(&press(&modifiers, key))
        })?
        .release(|| {});
    Ok(())
}

/// Performs one event. Whatever it presses is in `holds` before it is down.
pub(crate) fn actuate(
    poster: &Poster,
    cache: &ElementCache,
    event: &InputEvent,
    display: &DisplayInfo,
    holds: &Holds<'_>,
    still_allowed: &dyn Fn() -> bool,
) -> HarnessResult<()> {
    let check = || {
        if !still_allowed() || holds.aborted() {
            return Err(stopped("stopped"));
        }
        if poster.is_locked() {
            return Err(stopped("the screen saver is on"));
        }
        Ok(())
    };
    check()?;
    let displays = display::displays(poster.server())?;
    let locate = |at: &LogicalPoint| geometry::pixel_of(&displays, Some(display), *at);
    if !matches!(event, InputEvent::Move { .. } | InputEvent::AxAction { .. })
        && poster.is_anything_held()?
    {
        return Err(stopped("a person holds a key or a mouse button"));
    }
    match event {
        InputEvent::Click { at, button, count } => {
            if !(1..=3).contains(count) {
                return Err(HarnessError::invalid(format!(
                    "click count {count} is not 1-3"
                )));
            }
            click(poster, holds, check, locate(at)?, (*button, *count))
        }
        InputEvent::Move { to } => poster.move_to(locate(to)?),
        InputEvent::Drag { from, to } => drag(poster, holds, check, (locate(from)?, locate(to)?)),
        InputEvent::Scroll { at, dx, dy } => {
            let at = locate(at)?;
            poster.move_to(at)?;
            poster.check_owner(at)?;
            check()?;
            scroll(poster, *dx, *dy)
        }
        InputEvent::Type { text } => type_text(poster, cache, holds, check, text),
        InputEvent::Key { chord } => {
            let strokes = keys::strokes(chord::parse_chord(chord)?)?;
            press_chord(poster, holds, check, &strokes)
        }
        InputEvent::AxAction { element_id, action } => cache.perform(element_id, action),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swapped_mouse_still_clicks_what_was_asked() {
        let swapped = [3, 2, 1, 5, 4];
        assert_eq!(physical(&swapped, LEFT).expect("left"), 3);
        assert_eq!(physical(&swapped, WHEEL_UP).expect("up"), 5);
        assert_eq!(physical(&[1, 2, 3], LEFT).expect("left"), 1);
        assert!(physical(&[1, 2, 3], WHEEL_LEFT).is_err());
    }

    #[test]
    fn a_chord_goes_down_and_up_in_mirrored_order() {
        assert_eq!(
            press(&[37, 50], 52),
            [
                Fake::Key(37, true),
                Fake::Key(50, true),
                Fake::Key(52, true),
                Fake::Key(52, false),
                Fake::Key(50, false),
                Fake::Key(37, false),
            ]
        );
    }

    #[test]
    fn line_ends_are_keys_and_control_characters_are_refused() {
        assert_eq!(
            symbols("a\r\nb\tc").expect("text"),
            [0x61, RETURN, 0x62, TAB, 0x63]
        );
        assert!(symbols("a\u{1b}b").is_err());
    }

    #[test]
    fn bits_name_keys_by_their_number() {
        let mut keys = [0u8; 32];
        keys[4] = 0b100;
        assert!(is_set(&keys, 34));
        assert!(!is_set(&keys, 33));
        assert!(!is_set(&keys, 4000));
    }
}
