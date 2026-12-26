//! Mouse and keyboard for the shared window.
//!
//! No click goes out before the picture of the window shows the pointer at its
//! target, and none without the key that the person holds down for it.

use std::cell::{Cell, RefCell};
use std::thread;
use std::time::Duration;

use lattice_control_core::chord;
use lattice_control_core::held::Gesture;
use lattice_control_core::port::Holds;
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint, MouseButton};
use lattice_harness_api::{HarnessError, HarnessResult};

use super::desk::{stopped, Desk};
use super::eis::Act;
use super::window::Picked;
use crate::atspi::ElementCache;
use crate::caps::Pointing;
use crate::geometry::{self, Pixel};
use crate::keys::{self, Strokes};
use crate::layout::{Layout, Stroke};

const DRAG_STEPS: i64 = 12;
const STEP_DELAY: Duration = Duration::from_millis(8);
const CHUNK: usize = 20;
/// The wait for a program to show what was typed.
const READING: Duration = Duration::from_millis(150);
const NOWHERE: LogicalPoint = LogicalPoint { x: 0.0, y: 0.0 };

const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const MIDDLE: u32 = 0x112;
const ESCAPE: u32 = 1;
const TAB: u32 = 15;
const RETURN: u32 = 28;
const NO_LOCKS: u32 = 0;

/// The keys of a text. Line ends and tabs are keys and no characters.
fn text_strokes(text: &str, layout: &Layout) -> HarnessResult<Vec<Stroke>> {
    let plain = |key| Ok(Stroke { key, shift: false });
    text.replace("\r\n", "\n")
        .chars()
        .map(|character| match character {
            '\n' | '\r' => plain(RETURN),
            '\t' => plain(TAB),
            other if other.is_control() => {
                Err(HarnessError::invalid("a control character in the text"))
            }
            other => layout.stroke(other).ok_or_else(|| {
                HarnessError::unsupported("typing characters that this keyboard has no key for")
            }),
        })
        .collect()
}

fn press(modifiers: &[u32], key: u32) -> Vec<Act> {
    let down = modifiers.iter().map(|code| Act::Key(*code, true));
    let up = modifiers.iter().rev().map(|code| Act::Key(*code, false));
    down.chain([Act::Key(key, true), Act::Key(key, false)])
        .chain(up)
        .collect()
}

/// The key of a chord. Letters are looked up in the layout, and one that it
/// does not have is still a key at the same place.
fn chord_key(strokes: &Strokes, layout: &Layout) -> HarnessResult<u32> {
    let printed = char::from_u32(strokes.key.symbol)
        .filter(|character| character.is_ascii_graphic() || *character == ' ');
    match printed.and_then(|character| layout.stroke(character)) {
        Some(stroke) if stroke.shift => Err(HarnessError::unsupported("this key on this keyboard")),
        Some(stroke) => Ok(stroke.key),
        None => Ok(strokes.key.evdev),
    }
}

struct Hand<'a> {
    desk: &'a Desk,
    holds: &'a Holds<'a>,
    still_allowed: &'a dyn Fn() -> bool,
}

impl Hand<'_> {
    fn check(&self) -> HarnessResult<()> {
        if !(self.still_allowed)() || self.holds.aborted() {
            return Err(stopped("stopped"));
        }
        self.desk.check()
    }

    /// Clicks need the person's own key the whole time.
    fn check_key(&self) -> HarnessResult<()> {
        self.check()?;
        if self.desk.caps().pointing == Pointing::Never {
            return Err(HarnessError::unsupported(
                "clicking at a place on this desktop",
            ));
        }
        if !self.desk.agreement.ties.key_is_held() {
            return Err(stopped(
                "clicks only work while the person holds down the key they chose for it",
            ));
        }
        Ok(())
    }

    /// Brings the pointer to its target with everything checked before and
    /// after.
    fn aim(&self, at: Pixel) -> HarnessResult<Picked> {
        self.check_key()?;
        self.desk.input()?.check_modifiers(NO_LOCKS)?;
        let picked = self.desk.target()?;
        self.desk.point_at(at, &picked)?;
        self.check_key()?;
        Ok(picked)
    }

    fn click(&self, at: Pixel, button: MouseButton, count: u8) -> HarnessResult<()> {
        let button = match button {
            MouseButton::Left => LEFT,
            MouseButton::Middle => MIDDLE,
            MouseButton::Right => RIGHT,
        };
        self.aim(at)?;
        for _ in 0..count {
            self.check_key()?;
            if !self.desk.is_at(at) {
                return Err(stopped("the pointer left the target"));
            }
            self.holds
                .press(Gesture::Press, button, at.point(), || {
                    self.desk
                        .send_here(&[Act::Button(button, true), Act::Button(button, false)])
                })?
                .release(|| {});
        }
        Ok(())
    }

    fn drag(&self, from: Pixel, to: Pixel) -> HarnessResult<()> {
        self.check_key()?;
        if !self.desk.caps().holding {
            return Err(HarnessError::unsupported(
                "dragging on a desktop that may not let go by itself",
            ));
        }
        let picked = self.aim(to)?;
        self.desk.point_at(from, &picked)?;
        self.check_key()?;
        let last = Cell::new(from);
        let held = RefCell::new(Some(self.holds.press(
            Gesture::Drag,
            LEFT,
            from.point(),
            || self.desk.send_here(&[Act::Button(LEFT, true)]),
        )?));
        let let_go = || {
            if let Some(held) = held.borrow_mut().take() {
                held.release(|| {
                    let _ = self.desk.send_here(&[Act::Button(LEFT, false)]);
                });
            }
        };
        let result = (|| {
            for step in 1..=DRAG_STEPS {
                self.check_key()?;
                if !self.desk.is_at(last.get()) {
                    return Err(stopped("the pointer left the path of the drag"));
                }
                let part = |from: i64, to: i64| from + (to - from) * step / DRAG_STEPS;
                last.set(Pixel {
                    x: part(from.x, to.x),
                    y: part(from.y, to.y),
                });
                if let Some(held) = held.borrow().as_ref() {
                    held.beat(last.get().point());
                }
                self.desk.follow_to(last.get())?;
                thread::sleep(STEP_DELAY);
            }
            self.check_key()?;
            let_go();
            Ok(())
        })();
        if result.is_err() {
            if !self.holds.aborted() {
                let _ = self.desk.send_here(&press(&[], ESCAPE));
                thread::sleep(STEP_DELAY);
                let _ = self.desk.follow_to(from);
            }
            let_go();
        }
        result
    }

    fn scroll(&self, at: Pixel, dx: i32, dy: i32) -> HarnessResult<()> {
        self.aim(at)?;
        let turn = |lines: i32, forward: i32| {
            let notch = if lines > 0 { -forward } else { forward };
            (0..keys::notches(lines)).map(move |_| notch)
        };
        let acts: Vec<Act> = turn(dy, 1)
            .map(|down| Act::Wheel(0, down))
            .chain(turn(dx, 1).map(|right| Act::Wheel(right, 0)))
            .collect();
        if !self.desk.is_at(at) {
            return Err(stopped("the pointer left the target"));
        }
        self.desk.send_here(&acts)
    }

    fn type_text(&self, cache: &ElementCache, text: &str) -> HarnessResult<()> {
        let front = self.desk.target()?;
        let input = self.desk.input()?;
        let pid = front.window.pid;
        if cache.fill_focused(pid, text)? {
            return Ok(());
        }
        let strokes = text_strokes(text, &input.layout()?)?;
        for chunk in strokes.chunks(CHUNK) {
            self.check()?;
            input.layout()?;
            if self.desk.target()?.window.key != front.window.key {
                return Err(stopped("another window came to the front"));
            }
            let first = chunk.first().map_or(0, |stroke| stroke.key);
            let shift = [keys::SHIFT.evdev];
            let acts: Vec<Act> = chunk
                .iter()
                .flat_map(|stroke| press(&shift[usize::from(!stroke.shift)..], stroke.key))
                .collect();
            self.holds
                .press(Gesture::Key, first, NOWHERE, || input.send(&acts, None))?
                .release(|| {});
        }
        thread::sleep(READING);
        self.check()?;
        cache.check_typed(pid, text)
    }

    fn press_chord(&self, strokes: &Strokes) -> HarnessResult<()> {
        self.desk.target()?;
        let input = self.desk.input()?;
        let key = chord_key(strokes, &input.layout()?)?;
        let modifiers: Vec<u32> = strokes.modifiers.iter().map(|key| key.evdev).collect();
        self.check()?;
        self.holds
            .press(Gesture::Key, key, NOWHERE, || {
                input.send(&press(&modifiers, key), None)
            })?
            .release(|| {});
        Ok(())
    }
}

/// Performs one event. Whatever it presses is in `holds` before it is down.
pub(super) fn actuate(
    desk: &Desk,
    cache: &ElementCache,
    event: &InputEvent,
    display: &DisplayInfo,
    holds: &Holds<'_>,
    still_allowed: &dyn Fn() -> bool,
) -> HarnessResult<()> {
    let hand = Hand {
        desk,
        holds,
        still_allowed,
    };
    hand.check()?;
    let displays = [desk.display()?];
    let locate = |at: &LogicalPoint| geometry::pixel_of(&displays, Some(display), *at);
    let _own = desk.moves.by_program();
    match event {
        InputEvent::Click { at, button, count } => {
            if !(1..=3).contains(count) {
                return Err(HarnessError::invalid(format!(
                    "click count {count} is not 1-3"
                )));
            }
            hand.click(locate(at)?, *button, *count)
        }
        InputEvent::Move { to } => hand.aim(locate(to)?).map(|_| ()),
        InputEvent::Drag { from, to } => hand.drag(locate(from)?, locate(to)?),
        InputEvent::Scroll { at, dx, dy } => hand.scroll(locate(at)?, *dx, *dy),
        InputEvent::Type { text } => hand.type_text(cache, text),
        InputEvent::Key { chord } => hand.press_chord(&keys::strokes(chord::parse_chord(chord)?)?),
        InputEvent::AxAction { element_id, action } => {
            if !desk.caps().control_actions {
                return Err(stopped("the person shared the window without input"));
            }
            desk.target()?;
            cache.perform(element_id, action)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: &str = r#"xkb_keymap {
xkb_keycodes "a" { <AC01> = 38; <AE01> = 10; <AB03> = 54; };
xkb_symbols "a" {
	key <AC01> { [ a, A ] };
	key <AE01> { [ exclam, 1 ] };
	key <AB03> { [ c, C ] };
};
};"#;

    fn layout() -> Layout {
        Layout::read(LAYOUT, 0).expect("layout")
    }

    #[test]
    fn a_text_becomes_keys_or_is_refused_as_a_whole() {
        let keys = |text| {
            text_strokes(text, &layout()).map(|all| {
                all.iter()
                    .map(|stroke| (stroke.key, stroke.shift))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            keys("aA\r\n\t").expect("keys"),
            [(30, false), (30, true), (RETURN, false), (TAB, false)]
        );
        assert!(keys("a한").is_err());
        assert!(keys("a\u{1b}").is_err());
    }

    #[test]
    fn a_chord_uses_the_layout_and_goes_up_in_mirrored_order() {
        let chord = |name: &str| {
            let parts: Vec<String> = name.split('+').map(String::from).collect();
            keys::strokes(chord::parse_chord(&parts).expect("chord")).expect("strokes")
        };
        assert_eq!(chord_key(&chord("ctrl+c"), &layout()).expect("c"), 46);
        assert_eq!(chord_key(&chord("ctrl+z"), &layout()).expect("z"), 44);
        assert!(chord_key(&chord("ctrl+1"), &layout()).is_err());
        assert_eq!(
            press(&[29, 42], 46),
            [
                Act::Key(29, true),
                Act::Key(42, true),
                Act::Key(46, true),
                Act::Key(46, false),
                Act::Key(42, false),
                Act::Key(29, false),
            ]
        );
    }
}
