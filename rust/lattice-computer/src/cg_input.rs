use std::sync::Arc;
use std::thread;
use std::time::Duration;

use core_foundation_sys::base::CFRelease;
use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, InputInjector, LogicalPoint, MouseButton,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::ax::ElementCache;
use crate::coords;
use crate::desktop;
use crate::ffi;
use crate::input::{self, KeyChord};
use crate::permissions;

const STEP_DELAY: Duration = Duration::from_millis(8);
const DRAG_STEPS: u32 = 12;

struct Owned(*mut std::ffi::c_void);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `Owned` only wraps CF objects returned by Create functions, so this value holds the single +1 reference being released, and only when non-null.
            unsafe { CFRelease(self.0 as *const _) };
        }
    }
}

struct Poster {
    source: Owned,
}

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
    fn new() -> Self {
        Self {
            // SAFETY: `CGEventSourceCreate` takes a plain state id and returns an owned source (or null), which `Owned` releases.
            source: Owned(unsafe { ffi::CGEventSourceCreate(ffi::SOURCE_HID_STATE) }),
        }
    }

    fn post(&self, event: Owned) {
        // SAFETY: `event` is a non-null CGEvent owned by this frame; posting does not take ownership and it is released when `event` drops.
        unsafe { ffi::CGEventPost(ffi::HID_EVENT_TAP, event.0) };
        thread::sleep(STEP_DELAY);
    }

    fn mouse(&self, kind: u32, at: ffi::CgPoint, button: u32, clicks: i64) -> HarnessResult<()> {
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
        self.post(event);
        Ok(())
    }

    fn key(&self, chord: KeyChord, down: bool) -> HarnessResult<()> {
        let event = created(
            // SAFETY: `self.source` is a live event source (null is accepted by CG); the returned event is checked for null by `created`.
            unsafe { ffi::CGEventCreateKeyboardEvent(self.source.0, chord.key_code, down) },
            "keyboard",
        )?;
        // SAFETY: `event` was checked non-null by `created` and is owned for the rest of this call.
        unsafe { ffi::CGEventSetFlags(event.0, chord.flags) };
        self.post(event);
        Ok(())
    }

    fn text(&self, chunk: &[u16]) -> HarnessResult<()> {
        for down in [true, false] {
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
            self.post(event);
        }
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

fn inject_blocking(
    cache: &ElementCache,
    event: InputEvent,
    display: DisplayInfo,
) -> HarnessResult<()> {
    permissions::require_accessibility()?;
    let poster = Poster::new();
    match event {
        InputEvent::Click { at, button, count } => {
            if !(1..=3).contains(&count) {
                return Err(HarnessError::invalid(format!(
                    "click count {count} is not 1-3"
                )));
            }
            let point = locate(&display, at)?;
            let (down, up, code) = button_codes(button);
            poster.mouse(ffi::EVENT_MOUSE_MOVED, point, ffi::MOUSE_BUTTON_LEFT, 0)?;
            for click in 1..=i64::from(count) {
                poster.mouse(down, point, code, click)?;
                poster.mouse(up, point, code, click)?;
            }
            Ok(())
        }
        InputEvent::Move { to } => {
            let point = locate(&display, to)?;
            poster.mouse(ffi::EVENT_MOUSE_MOVED, point, ffi::MOUSE_BUTTON_LEFT, 0)
        }
        InputEvent::Drag { from, to } => {
            let start = locate(&display, from)?;
            let end = locate(&display, to)?;
            poster.mouse(ffi::EVENT_MOUSE_MOVED, start, ffi::MOUSE_BUTTON_LEFT, 0)?;
            poster.mouse(ffi::EVENT_LEFT_DOWN, start, ffi::MOUSE_BUTTON_LEFT, 1)?;
            for step in 1..=DRAG_STEPS {
                let t = f64::from(step) / f64::from(DRAG_STEPS);
                let point = ffi::CgPoint {
                    x: start.x + (end.x - start.x) * t,
                    y: start.y + (end.y - start.y) * t,
                };
                poster.mouse(ffi::EVENT_LEFT_DRAGGED, point, ffi::MOUSE_BUTTON_LEFT, 0)?;
            }
            poster.mouse(ffi::EVENT_LEFT_UP, end, ffi::MOUSE_BUTTON_LEFT, 1)
        }
        InputEvent::Scroll { at, dx, dy } => {
            let point = locate(&display, at)?;
            poster.mouse(ffi::EVENT_MOUSE_MOVED, point, ffi::MOUSE_BUTTON_LEFT, 0)?;
            poster.scroll(dx, dy)
        }
        InputEvent::Type { text } => {
            if secure_input_enabled() {
                return Err(HarnessError::denied(
                    "secure_input",
                    "secure event input is enabled system-wide; typing is blocked",
                ));
            }
            for chunk in input::utf16_chunks(&text) {
                poster.text(&chunk)?;
            }
            Ok(())
        }
        InputEvent::Key { chord } => {
            let chord = input::parse_chord(&chord)?;
            poster.key(chord, true)?;
            poster.key(chord, false)
        }
        InputEvent::AxAction { element_id, action } => cache.perform(&element_id, &action),
    }
}

#[derive(Clone)]
pub struct CgInputInjector {
    cache: Arc<ElementCache>,
}

impl CgInputInjector {
    pub fn new(cache: Arc<ElementCache>) -> Self {
        Self { cache }
    }
}

impl InputInjector for CgInputInjector {
    fn inject<'a>(
        &'a self,
        event: InputEvent,
        display: DisplayInfo,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        let cache = self.cache.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || inject_blocking(&cache, event, display))
                .await
                .map_err(|error| HarnessError::internal(format!("input task failed: {error}")))?
        })
    }
}
