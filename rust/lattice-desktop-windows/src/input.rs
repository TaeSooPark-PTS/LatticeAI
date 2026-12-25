//! Mouse and keyboard, sent so that Windows treats them as one gesture.

use std::cell::{Cell, RefCell};
use std::thread;
use std::time::{Duration, Instant};

use lattice_control_core::chord::{self, KeyChord};
use lattice_control_core::coords::PixelRect;
use lattice_control_core::grab::sensitive_app;
use lattice_control_core::held::Gesture;
use lattice_control_core::port::Holds;
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint, MouseButton};
use lattice_harness_api::{HarnessError, HarnessResult};
use windows::Win32::Foundation::{HANDLE, POINT};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_CONTROL_FLAGS,
    DESKTOP_READOBJECTS, UOI_NAME,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SystemParametersInfoW, SM_SWAPBUTTON, SPI_GETWHEELSCROLLLINES,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WHEEL_DELTA,
};

use crate::display::{self, PerMonitor};
use crate::geometry::{self, Pixel};
use crate::keys::{self, Strokes};
use crate::process;
use crate::uia::ElementCache;
use crate::win::text;
use crate::window::{self, Seen};

const DRAG_STEPS: i64 = 12;
const STEP_DELAY: Duration = Duration::from_millis(8);
const LANDING: Duration = Duration::from_millis(50);
const POLL: Duration = Duration::from_millis(2);
const TOLERANCE: i64 = 1;
const NOWHERE: LogicalPoint = LogicalPoint { x: 0.0, y: 0.0 };
const HAND_KEYS: [u16; 9] = [
    0x01,
    0x02,
    0x04,
    keys::SHIFT,
    keys::CONTROL,
    keys::ALT,
    keys::LEFT_WIN,
    keys::RIGHT_WIN,
    keys::PACKET,
];

/// Whether Windows reports a key or button as down right now.
pub(crate) fn is_down(key: u16) -> bool {
    // SAFETY: The call takes a plain number and only reads input state.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

fn stopped(reason: &str) -> HarnessError {
    HarnessError::denied("input", reason)
}

/// Whether the ordinary desktop receives input, and not the lock screen or a
/// question of Windows about administrator rights.
pub(crate) fn ordinary_desktop() -> bool {
    let mut name = [0u16; 64];
    // SAFETY: The desktop is closed right after its name went into the writable buffer, whose size is given.
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return false;
        };
        let read = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        );
        let _ = CloseDesktop(desktop);
        read.is_ok() && text(&name).eq_ignore_ascii_case("default")
    }
}

/// Sends input that carries the marker of this process.
pub(crate) struct Poster {
    marker: usize,
}

impl Poster {
    pub(crate) fn new(marker: i64) -> Self {
        Self {
            marker: marker as usize,
        }
    }

    fn mouse(&self, at: (i32, i32), data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: at.0,
                    dy: at.1,
                    mouseData: data as u32,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: self.marker,
                },
            },
        }
    }

    fn moved(&self, desktop: PixelRect, at: Pixel) -> HarnessResult<INPUT> {
        Ok(self.mouse(
            geometry::absolute(desktop, at)?,
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        ))
    }

    fn key(&self, key: u16, up: bool) -> INPUT {
        // SAFETY: The call only looks up a number.
        let scan = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) } as u16;
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        if keys::is_extended(key) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        self.keyboard(key, scan, flags)
    }

    fn unit(&self, unit: u16, up: bool) -> INPUT {
        let flags = if up {
            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
        } else {
            KEYEVENTF_UNICODE
        };
        self.keyboard(0, unit, flags)
    }

    fn keyboard(&self, key: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(key),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: self.marker,
                },
            },
        }
    }

    /// Sends everything at once, so nothing of the person gets in between.
    fn send(&self, inputs: &[INPUT]) -> HarnessResult<()> {
        // SAFETY: Every element is a complete INPUT, and its size is given.
        let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            return Ok(());
        }
        Err(HarnessError::tool(
            "input_inject",
            format!("Windows took {sent} of {} input events", inputs.len()),
            true,
        ))
    }

    /// Moves the pointer and makes sure that it arrived.
    fn move_to(&self, desktop: PixelRect, at: Pixel) -> HarnessResult<()> {
        self.send(&[self.moved(desktop, at)?])?;
        let deadline = Instant::now() + LANDING;
        loop {
            let found = cursor()?;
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

    fn strokes(&self, strokes: &Strokes) -> Vec<INPUT> {
        let held = strokes.modifiers.iter();
        held.clone()
            .chain([&strokes.key])
            .map(|key| self.key(*key, false))
            .chain(
                [&strokes.key]
                    .into_iter()
                    .chain(held.rev())
                    .map(|key| self.key(*key, true)),
            )
            .collect()
    }

    pub(crate) fn escape(&self) -> HarnessResult<()> {
        self.send(&[self.key(keys::ESCAPE, false), self.key(keys::ESCAPE, true)])
    }

    /// Lets go of a button or key where the pointer stands.
    pub(crate) fn let_go(&self, key: u16) -> HarnessResult<()> {
        let up = match key {
            0x01 => self.mouse((0, 0), 0, MOUSEEVENTF_LEFTUP),
            0x02 => self.mouse((0, 0), 0, MOUSEEVENTF_RIGHTUP),
            0x04 => self.mouse((0, 0), 0, MOUSEEVENTF_MIDDLEUP),
            keys::PACKET => return Ok(()),
            _ => self.key(key, true),
        };
        self.send(&[up])
    }
}

pub(crate) fn cursor() -> HarnessResult<Pixel> {
    let _aware = PerMonitor::enter()?;
    let mut at = POINT::default();
    // SAFETY: `at` is writable.
    unsafe { GetCursorPos(&mut at) }.map_err(crate::win::failed("find the pointer"))?;
    Ok(Pixel {
        x: i64::from(at.x),
        y: i64::from(at.y),
    })
}

/// The physical button that acts as `button`, with its key number. Windows
/// exchanges left and right after the input was sent.
fn button_of(button: MouseButton, swapped: bool) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS, u16) {
    let left = (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0x01);
    let right = (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0x02);
    match (button, swapped) {
        (MouseButton::Left, false) | (MouseButton::Right, true) => left,
        (MouseButton::Right, false) | (MouseButton::Left, true) => right,
        (MouseButton::Middle, _) => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0x04),
    }
}

/// The physical button behind one that Windows reports after the exchange.
pub(crate) fn physical_button(reported: u16) -> u16 {
    if is_swapped() {
        3 - reported
    } else {
        reported
    }
}

fn is_swapped() -> bool {
    // SAFETY: The call only reads a number.
    unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 }
}

/// How far to turn the wheel for a number of lines, in whole notches, since
/// some programs ignore less.
fn wheel(lines: i32, per_notch: u32) -> i32 {
    let per_notch = match per_notch {
        0 | u32::MAX => 3,
        lines => i32::try_from(lines).unwrap_or(3),
    };
    let notches = (lines.unsigned_abs() as i32).div_euclid(per_notch)
        + i32::from(lines.unsigned_abs() as i32 % per_notch != 0);
    (notches * WHEEL_DELTA as i32).saturating_mul(lines.signum())
}

fn lines_per_notch() -> u32 {
    let mut lines = 3u32;
    // SAFETY: The setting is a 32-bit number, which is what the pointer leads to.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&mut lines as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.map_or(3, |()| lines)
}

/// The window in front, if this process may act on it.
fn target() -> HarnessResult<Seen> {
    let front = window::front()?;
    process::check_rights(front.pid)?;
    if sensitive_app(&process::app_id(front.pid)) {
        return Err(stopped(
            "the window in front belongs to a sensitive application",
        ));
    }
    Ok(front)
}

fn check_owner(at: Pixel) -> HarnessResult<()> {
    let front = target()?;
    let hit = window::topmost_at(&window::placed()?, at)?;
    if hit.pid != front.pid {
        return Err(stopped("another application covers the target"));
    }
    process::check_rights(hit.pid)
}

fn point(at: Pixel) -> LogicalPoint {
    LogicalPoint {
        x: at.x as f64,
        y: at.y as f64,
    }
}

fn click(
    poster: &Poster,
    holds: &Holds<'_>,
    check: impl Fn() -> HarnessResult<()>,
    desktop: PixelRect,
    at: Pixel,
    (button, count): (MouseButton, u8),
) -> HarnessResult<()> {
    let (down, up, code) = button_of(button, is_swapped());
    for _ in 0..count {
        // WHY: Windows does not even move the pointer over a window of an administrator.
        check_owner(at)?;
        poster.move_to(desktop, at)?;
        check_owner(at)?;
        check()?;
        let gesture = [
            poster.moved(desktop, at)?,
            poster.mouse((0, 0), 0, down),
            poster.mouse((0, 0), 0, up),
        ];
        holds
            .press(Gesture::Press, u32::from(code), point(at), || {
                poster.send(&gesture)
            })?
            .release(|| {});
    }
    Ok(())
}

fn drag(
    poster: &Poster,
    holds: &Holds<'_>,
    check: impl Fn() -> HarnessResult<()>,
    desktop: PixelRect,
    (from, to): (Pixel, Pixel),
) -> HarnessResult<()> {
    let (down, _, code) = button_of(MouseButton::Left, is_swapped());
    check_owner(from)?;
    poster.move_to(desktop, from)?;
    check_owner(from)?;
    check_owner(to)?;
    check()?;
    let last = Cell::new(from);
    let press = RefCell::new(Some(holds.press(
        Gesture::Drag,
        u32::from(code),
        point(from),
        || poster.send(&[poster.moved(desktop, from)?, poster.mouse((0, 0), 0, down)]),
    )?));
    let let_go = || {
        if let Some(press) = press.borrow_mut().take() {
            press.release(|| {
                let _ = poster.let_go(code);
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
            if let Some(press) = press.borrow().as_ref() {
                press.beat(point(last.get()));
            }
            poster.move_to(desktop, last.get())?;
            thread::sleep(STEP_DELAY);
        }
        check_owner(to)?;
        check()?;
        let_go();
        Ok(())
    })();
    if result.is_err() {
        if !holds.aborted() {
            let _ = poster.escape();
            thread::sleep(STEP_DELAY);
            let _ = poster
                .moved(desktop, from)
                .and_then(|back| poster.send(&[back]));
        }
        let_go();
    }
    result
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
    let poster = Poster::new(marker);
    let check = || {
        if !still_allowed() || holds.aborted() {
            return Err(stopped("stopped"));
        }
        if !ordinary_desktop() {
            return Err(stopped("Windows shows a protected screen"));
        }
        Ok(())
    };
    check()?;
    let desktop = display::virtual_screen()?;
    let displays = display::displays()?;
    let locate = |at: &LogicalPoint| geometry::pixel_of(&displays, Some(display), *at);
    if !matches!(event, InputEvent::Move { .. } | InputEvent::AxAction { .. })
        && HAND_KEYS.iter().any(|key| is_down(*key))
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
            click(
                &poster,
                holds,
                check,
                desktop,
                locate(at)?,
                (*button, *count),
            )
        }
        InputEvent::Move { to } => poster.move_to(desktop, locate(to)?),
        InputEvent::Drag { from, to } => {
            drag(&poster, holds, check, desktop, (locate(from)?, locate(to)?))
        }
        InputEvent::Scroll { at, dx, dy } => {
            let at = locate(at)?;
            check_owner(at)?;
            poster.move_to(desktop, at)?;
            check_owner(at)?;
            check()?;
            let lines = lines_per_notch();
            let turns: Vec<INPUT> = [
                (wheel(*dy, lines), MOUSEEVENTF_WHEEL),
                (wheel(*dx, lines).saturating_neg(), MOUSEEVENTF_HWHEEL),
            ]
            .into_iter()
            .filter(|(turn, _)| *turn != 0)
            .map(|(turn, axis)| poster.mouse((0, 0), turn, axis))
            .collect();
            poster.send(&turns)
        }
        InputEvent::Type { text } => {
            let front = target()?;
            if cache.fill_focused(front.pid, text)? {
                return Ok(());
            }
            for chunk in chord::utf16_chunks(text) {
                check()?;
                if target()? != front {
                    return Err(stopped("another window came to the front"));
                }
                let units: Vec<INPUT> = chunk
                    .iter()
                    .flat_map(|unit| [poster.unit(*unit, false), poster.unit(*unit, true)])
                    .collect();
                holds
                    .press(Gesture::Key, u32::from(keys::PACKET), NOWHERE, || {
                        poster.send(&units)
                    })?
                    .release(|| {});
                thread::sleep(POLL);
            }
            check()
        }
        InputEvent::Key { chord } => {
            let strokes = keys::strokes(chord::parse_chord(chord)?)?;
            target()?;
            check()?;
            holds
                .press(Gesture::Key, u32::from(strokes.key), NOWHERE, || {
                    poster.send(&poster.strokes(&strokes))
                })?
                .release(|| {});
            Ok(())
        }
        InputEvent::AxAction { element_id, action } => cache.perform(element_id, action),
    }
}

/// The keys that a chord of the kill switch is compared by.
pub(crate) fn chord_now(key: u16) -> Option<KeyChord> {
    keys::chord_code(key).map(|key_code| KeyChord {
        key_code,
        flags: keys::chord_flags(is_down),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swapped_mouse_still_clicks_what_was_asked() {
        assert_eq!(button_of(MouseButton::Left, false).2, 1);
        assert_eq!(button_of(MouseButton::Left, true).2, 2);
        assert_eq!(button_of(MouseButton::Right, true).2, 1);
        assert_eq!(button_of(MouseButton::Middle, true).2, 4);
    }

    #[test]
    fn the_wheel_turns_in_whole_notches() {
        assert_eq!(wheel(1, 3), 120);
        assert_eq!(wheel(-7, 3), -360);
        assert_eq!(wheel(0, 3), 0);
        assert_eq!(wheel(5, u32::MAX), 240);
    }

    #[test]
    fn a_chord_goes_down_and_up_in_mirrored_order() {
        let poster = Poster::new(7);
        let strokes = Strokes {
            modifiers: vec![keys::CONTROL, keys::SHIFT],
            key: 0x5A,
        };
        // SAFETY: Every element was built as keyboard input.
        let order: Vec<(u16, bool, usize)> = poster
            .strokes(&strokes)
            .iter()
            .map(|input| unsafe { input.Anonymous.ki })
            .map(|key| {
                (
                    key.wVk.0,
                    key.dwFlags.contains(KEYEVENTF_KEYUP),
                    key.dwExtraInfo,
                )
            })
            .collect();
        assert_eq!(
            order,
            [
                (0x11, false, 7),
                (0x10, false, 7),
                (0x5A, false, 7),
                (0x5A, true, 7),
                (0x10, true, 7),
                (0x11, true, 7),
            ]
        );
    }
}
