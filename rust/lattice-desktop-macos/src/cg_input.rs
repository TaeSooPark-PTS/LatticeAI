use std::thread;
use std::time::Duration;

use core_foundation_sys::base::CFRelease;
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint, MouseButton};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::ax::ElementCache;
use crate::desktop;
use crate::ffi;
use crate::permissions;
use lattice_control_core::chord::{self as input, KeyChord};
use lattice_control_core::coords;
use lattice_control_core::held::Gesture;
use lattice_control_core::port::Holds;

const STEP_DELAY: Duration = Duration::from_millis(2);
const DRAG_STEPS: u32 = 12;
const ESCAPE_KEY: u16 = 53;
const NOWHERE: LogicalPoint = LogicalPoint { x: 0.0, y: 0.0 };

fn drag_steps(
    check: impl Fn() -> HarnessResult<()>,
    move_step: impl Fn(u32) -> HarnessResult<()>,
    release: impl FnOnce() -> HarnessResult<()>,
    cancel: impl FnOnce(),
    release_after_cancel: impl FnOnce(),
) -> HarnessResult<()> {
    let result = (|| {
        for step in 1..=DRAG_STEPS {
            check()?;
            move_step(step)?;
        }
        check()?;
        release()
    })();
    if result.is_err() {
        cancel();
        release_after_cancel();
    }
    result
}

struct Owned(*mut std::ffi::c_void);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `Owned` only wraps CF objects returned by Create functions, so this value holds the single +1 reference being released, and only when non-null.
            unsafe { CFRelease(self.0 as *const _) };
        }
    }
}

/// Creates and posts events that carry this process's marker.
pub(crate) struct Poster {
    source: Owned,
    marker: i64,
}

// SAFETY: the event source is only read when an event is created, which CoreGraphics allows from any one thread at a time, and `Poster` is not `Sync`.
unsafe impl Send for Poster {}

fn created(event: ffi::CgEventRef, what: &str) -> HarnessResult<Owned> {
    if event.is_null() {
        return Err(HarnessError::tool(
            "input_inject",
            format!("CoreGraphics could not create a {what} event"),
            true,
        ));
    }
    Ok(Owned(event))
}

impl Poster {
    pub(crate) fn new(marker: i64) -> Self {
        Self {
            marker,
            // SAFETY: `CGEventSourceCreate` takes a plain state id and returns an owned source (or null), which `Owned` releases.
            source: Owned(unsafe { ffi::CGEventSourceCreate(ffi::SOURCE_PRIVATE) }),
        }
    }

    pub(crate) fn is_ready(&self) -> bool {
        !self.source.0.is_null()
    }

    pub(crate) fn escape(&self) -> HarnessResult<()> {
        let chord = KeyChord {
            key_code: ESCAPE_KEY,
            flags: 0,
        };
        let up = self.key_event(chord, false)?;
        self.post(self.key_event(chord, true)?);
        self.post(up);
        Ok(())
    }

    /// Lets go of a button or key at the position given.
    pub(crate) fn let_go(&self, gesture: Gesture, code: u32, x: f64, y: f64) -> HarnessResult<()> {
        if gesture == Gesture::Key {
            let key_code = u16::try_from(code)
                .map_err(|_| HarnessError::invalid(format!("key code {code}")))?;
            self.post(self.key_event(KeyChord { key_code, flags: 0 }, false)?);
            return Ok(());
        }
        let kind = match code {
            ffi::MOUSE_BUTTON_LEFT => ffi::EVENT_LEFT_UP,
            ffi::MOUSE_BUTTON_RIGHT => ffi::EVENT_RIGHT_UP,
            _ => ffi::EVENT_OTHER_UP,
        };
        self.mouse(kind, ffi::CgPoint { x, y }, code, 1)
    }

    fn post(&self, event: Owned) {
        // SAFETY: `event` is a non-null CGEvent owned by this frame; posting does not take ownership and it is released when `event` drops.
        unsafe {
            ffi::CGEventSetIntegerValueField(event.0, ffi::SOURCE_USER_DATA, self.marker);
            ffi::CGEventPost(ffi::HID_EVENT_TAP, event.0)
        };
        thread::sleep(STEP_DELAY);
    }

    fn mouse(&self, kind: u32, at: ffi::CgPoint, button: u32, clicks: i64) -> HarnessResult<()> {
        self.post(self.mouse_event(kind, at, button, clicks)?);
        Ok(())
    }
    fn mouse_event(
        &self,
        kind: u32,
        at: ffi::CgPoint,
        button: u32,
        clicks: i64,
    ) -> HarnessResult<Owned> {
        let event = created(
            // SAFETY: `self.source` is a live event source (null is accepted by CG); the returned event is checked for null by `created`.
            unsafe { ffi::CGEventCreateMouseEvent(self.source.0, kind, at, button) },
            "mouse",
        )?;
        if clicks > 0 {
            // SAFETY: `event` was checked non-null by `created` and is owned for the rest of this call.
            unsafe {
                ffi::CGEventSetIntegerValueField(event.0, ffi::FIELD_MOUSE_CLICK_STATE, clicks)
            };
        }
        Ok(event)
    }
    fn key_event(&self, chord: KeyChord, down: bool) -> HarnessResult<Owned> {
        let event = created(
            // SAFETY: `self.source` is a live event source (null is accepted by CG); the returned event is checked for null by `created`.
            unsafe { ffi::CGEventCreateKeyboardEvent(self.source.0, chord.key_code, down) },
            "keyboard",
        )?;
        // SAFETY: `event` was checked non-null by `created` and is owned for the rest of this call.
        unsafe { ffi::CGEventSetFlags(event.0, chord.flags) };
        Ok(event)
    }
    fn text_event(&self, chunk: &[u16], down: bool) -> HarnessResult<Owned> {
        let event = created(
            // SAFETY: `self.source` is a live event source (null is accepted by CG); the returned event is checked for null by `created`.
            unsafe { ffi::CGEventCreateKeyboardEvent(self.source.0, 0, down) },
            "keyboard",
        )?;
        // SAFETY: `event` is non-null and owned here; `chunk` is a live UTF-16 slice and its exact length is passed.
        unsafe {
            ffi::CGEventSetFlags(event.0, 0);
            ffi::CGEventKeyboardSetUnicodeString(event.0, chunk.len(), chunk.as_ptr());
        }
        Ok(event)
    }

    /// Posts `down` and then `up`, which exists before anything is pressed.
    fn tap(
        &self,
        holds: &Holds<'_>,
        (gesture, code, at): (Gesture, u32, LogicalPoint),
        down: Owned,
        up: Owned,
    ) -> HarnessResult<()> {
        let press = holds.press(gesture, code, at, || {
            self.post(down);
            Ok(())
        })?;
        press.release(|| self.post(up));
        Ok(())
    }

    fn scroll(&self, dx: i32, dy: i32) -> HarnessResult<()> {
        let event = created(
            // SAFETY: `self.source` is a live event source (null is accepted by CG); the returned event is checked for null by `created`.
            unsafe {
                ffi::CGEventCreateScrollWheelEvent2(
                    self.source.0,
                    ffi::SCROLL_UNIT_LINE,
                    2,
                    dy,
                    dx,
                    0,
                )
            },
            "scroll",
        )?;
        self.post(event);
        Ok(())
    }
}

fn type_steps(
    text: &str,
    check: impl Fn() -> HarnessResult<()>,
    post: impl Fn(&[u16]) -> HarnessResult<()>,
) -> HarnessResult<()> {
    for chunk in input::utf16_chunks(text) {
        check()?;
        post(&chunk)?;
    }
    check()
}

fn button_codes(button: MouseButton) -> (u32, u32, u32) {
    match button {
        MouseButton::Left => (
            ffi::EVENT_LEFT_DOWN,
            ffi::EVENT_LEFT_UP,
            ffi::MOUSE_BUTTON_LEFT,
        ),
        MouseButton::Right => (
            ffi::EVENT_RIGHT_DOWN,
            ffi::EVENT_RIGHT_UP,
            ffi::MOUSE_BUTTON_RIGHT,
        ),
        MouseButton::Middle => (
            ffi::EVENT_OTHER_DOWN,
            ffi::EVENT_OTHER_UP,
            ffi::MOUSE_BUTTON_CENTER,
        ),
    }
}

fn locate(display: &DisplayInfo, point: LogicalPoint) -> HarnessResult<ffi::CgPoint> {
    let displays = desktop::displays()?;
    let owner = coords::resolve_display(&displays, Some(display), point)?;
    let snapped = coords::event_point(&owner, point)?;
    Ok(ffi::CgPoint {
        x: snapped.x,
        y: snapped.y,
    })
}

pub fn secure_input_enabled() -> bool {
    // SAFETY: `IsSecureEventInputEnabled` takes no arguments and only reads global input state.
    unsafe { ffi::IsSecureEventInputEnabled() != 0 }
}

fn check_owner(point: LogicalPoint) -> HarnessResult<()> {
    let pid = desktop::frontmost_pid()?;
    let windows = desktop::on_screen_windows()?;
    if desktop::topmost_at(&windows, point).map_or(true, |window| window.pid != pid)
        || lattice_control_core::grab::sensitive_app(&desktop::app_identity(pid).bundle_id)
    {
        return Err(HarnessError::denied(
            "input",
            "unknown, sensitive or occluded window owner",
        ));
    }
    Ok(())
}

fn drag(
    poster: &Poster,
    holds: &Holds<'_>,
    check: impl Fn() -> HarnessResult<()>,
    display: &DisplayInfo,
    (from, to): (LogicalPoint, LogicalPoint),
) -> HarnessResult<()> {
    let start = locate(display, from)?;
    let end = locate(display, to)?;
    let left = ffi::MOUSE_BUTTON_LEFT;
    let last = std::cell::Cell::new(LogicalPoint {
        x: start.x,
        y: start.y,
    });
    poster.mouse(ffi::EVENT_MOUSE_MOVED, start, left, 0)?;
    check_owner(from)?;
    check_owner(to)?;
    let down = poster.mouse_event(ffi::EVENT_LEFT_DOWN, start, left, 1)?;
    let give_back = poster.mouse_event(ffi::EVENT_LEFT_UP, start, left, 1)?;
    let drop_there = poster.mouse_event(ffi::EVENT_LEFT_UP, end, left, 1)?;
    check()?;
    let press = std::cell::RefCell::new(Some(holds.press(
        Gesture::Drag,
        left,
        last.get(),
        || {
            poster.post(down);
            Ok(())
        },
    )?));
    let let_go = |event| {
        if let Some(press) = press.borrow_mut().take() {
            press.release(|| poster.post(event));
        }
    };
    drag_steps(
        &check,
        |step| {
            let t = f64::from(step) / f64::from(DRAG_STEPS);
            let point = ffi::CgPoint {
                x: start.x + (end.x - start.x) * t,
                y: start.y + (end.y - start.y) * t,
            };
            last.set(LogicalPoint {
                x: point.x,
                y: point.y,
            });
            if let Some(press) = press.borrow().as_ref() {
                press.beat(last.get());
            }
            poster.mouse(ffi::EVENT_LEFT_DRAGGED, point, left, 0)
        },
        || {
            check_owner(to)?;
            check()?;
            let_go(drop_there);
            Ok(())
        },
        || {
            if !holds.aborted() {
                let _ = poster.escape();
            }
        },
        || let_go(give_back),
    )
}

/// Performs one event. Whatever it presses is in `holds` before it is down.
pub(crate) fn actuate(
    marker: i64,
    cache: &ElementCache,
    event: &InputEvent,
    display: &DisplayInfo,
    holds: &Holds<'_>,
    still_allowed: &dyn Fn() -> bool,
) -> HarnessResult<()> {
    permissions::require_accessibility()?;
    let poster = Poster::new(marker);
    if !poster.is_ready() {
        return Err(HarnessError::unsupported("private CGEvent source"));
    }
    let check = || {
        if !still_allowed() || holds.aborted() || secure_input_enabled() {
            Err(HarnessError::denied(
                "input",
                "stopped, or secure input is active",
            ))
        } else {
            Ok(())
        }
    };
    check()?;
    match event {
        InputEvent::Click { at, button, count } => {
            if !(1..=3).contains(count) {
                return Err(HarnessError::invalid(format!(
                    "click count {count} is not 1-3"
                )));
            }
            let point = locate(display, *at)?;
            let (down, up, code) = button_codes(*button);
            poster.mouse(ffi::EVENT_MOUSE_MOVED, point, ffi::MOUSE_BUTTON_LEFT, 0)?;
            for click in 1..=i64::from(*count) {
                check_owner(*at)?;
                let down = poster.mouse_event(down, point, code, click)?;
                let up = poster.mouse_event(up, point, code, click)?;
                check()?;
                let at = LogicalPoint {
                    x: point.x,
                    y: point.y,
                };
                poster.tap(holds, (Gesture::Press, code, at), down, up)?;
            }
            Ok(())
        }
        InputEvent::Move { to } => {
            let point = locate(display, *to)?;
            poster.mouse(ffi::EVENT_MOUSE_MOVED, point, ffi::MOUSE_BUTTON_LEFT, 0)
        }
        InputEvent::Drag { from, to } => drag(&poster, holds, check, display, (*from, *to)),
        InputEvent::Scroll { at, dx, dy } => {
            let point = locate(display, *at)?;
            poster.mouse(ffi::EVENT_MOUSE_MOVED, point, ffi::MOUSE_BUTTON_LEFT, 0)?;
            check_owner(*at)?;
            check()?;
            poster.scroll(*dx, *dy)
        }
        InputEvent::Type { text } => type_steps(text, check, |chunk| {
            let down = poster.text_event(chunk, true)?;
            let up = poster.text_event(chunk, false)?;
            poster.tap(holds, (Gesture::Key, 0, NOWHERE), down, up)
        }),
        InputEvent::Key { chord } => {
            let chord = input::parse_chord(chord)?;
            let down = poster.key_event(chord, true)?;
            let up = poster.key_event(chord, false)?;
            check()?;
            let code = u32::from(chord.key_code);
            poster.tap(holds, (Gesture::Key, code, NOWHERE), down, up)
        }
        InputEvent::AxAction { element_id, action } => cache.perform(element_id, action),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::AtomicKillSwitch;
    use lattice_harness_api::computer::KillSwitch;
    use std::cell::{Cell, RefCell};
    #[test]
    fn drag_aborts_before_the_next_move_and_escapes_before_release() {
        for fail in [true, false] {
            let events = RefCell::new(Vec::new());
            let switch = AtomicKillSwitch::new();
            let result = drag_steps(
                || {
                    if switch.aborted(0) {
                        Err(HarnessError::denied("drag", "abort"))
                    } else {
                        Ok(())
                    }
                },
                |_| {
                    events.borrow_mut().push("move");
                    if fail {
                        return Err(HarnessError::invalid("event failed"));
                    }
                    switch.engage("stop");
                    Ok(())
                },
                || panic!("unexpected drop"),
                || events.borrow_mut().push("escape"),
                || events.borrow_mut().push("up"),
            );
            assert!(result.is_err());
            assert_eq!(*events.borrow(), ["move", "escape", "up"]);
        }
    }
    #[test]
    fn long_type_checks_epoch_between_posts() {
        let switch = AtomicKillSwitch::new();
        let posts = Cell::new(0);
        let result = type_steps(
            &"x".repeat(5000),
            || {
                if switch.aborted(0) {
                    Err(HarnessError::denied("type", "abort"))
                } else {
                    Ok(())
                }
            },
            |_| {
                posts.set(posts.get() + 1);
                switch.engage("stop");
                switch.reset();
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(posts.get(), 1);
    }
}
