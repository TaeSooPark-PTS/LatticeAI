use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, InputInjector, InspectRequest, LogicalRect, UiElement, UiInspector,
    UiSnapshot,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::capture::{FrameSource, GrabPlan};
use crate::coords::{self, PixelRect};
use crate::input;
use crate::roi_diff::Frame;

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct ScriptedDesktop {
    snapshot: Mutex<UiSnapshot>,
    displays: Vec<DisplayInfo>,
    secure_input: AtomicBool,
    injected: Mutex<Vec<InputEvent>>,
}

impl ScriptedDesktop {
    pub fn new(snapshot: UiSnapshot) -> Self {
        let displays = vec![snapshot.display];
        Self {
            snapshot: Mutex::new(snapshot),
            displays,
            secure_input: AtomicBool::new(false),
            injected: Mutex::new(Vec::new()),
        }
    }

    pub fn with_displays(mut self, displays: Vec<DisplayInfo>) -> Self {
        self.displays = displays;
        self
    }

    pub fn set_secure_input(&self, enabled: bool) {
        self.secure_input.store(enabled, Ordering::SeqCst);
    }

    pub fn set_snapshot(&self, snapshot: UiSnapshot) {
        let mut current = guard(&self.snapshot);
        let _ = std::mem::replace(&mut *current, snapshot);
    }

    pub fn injected(&self) -> Vec<InputEvent> {
        guard(&self.injected).clone()
    }

    fn validate(&self, event: &InputEvent, display: &DisplayInfo) -> HarnessResult<()> {
        let points = match event {
            InputEvent::Click { at, count, .. } => {
                if !(1..=3).contains(count) {
                    return Err(HarnessError::invalid(format!(
                        "click count {count} is not 1-3"
                    )));
                }
                vec![*at]
            }
            InputEvent::Move { to } => vec![*to],
            InputEvent::Drag { from, to } => vec![*from, *to],
            InputEvent::Scroll { at, .. } => vec![*at],
            InputEvent::Type { .. } => {
                if self.secure_input.load(Ordering::SeqCst) {
                    return Err(HarnessError::denied(
                        "secure_input",
                        "secure event input is enabled system-wide; typing is blocked",
                    ));
                }
                Vec::new()
            }
            InputEvent::Key { chord } => {
                input::parse_chord(chord)?;
                Vec::new()
            }
            InputEvent::AxAction { element_id, .. } => {
                if !guard(&self.snapshot)
                    .elements
                    .iter()
                    .any(|element| &element.id == element_id)
                {
                    return Err(HarnessError::not_found(format!("element {element_id}")));
                }
                Vec::new()
            }
        };
        for point in points {
            let owner = coords::resolve_display(&self.displays, Some(display), point)?;
            coords::event_point(&owner, point)?;
        }
        Ok(())
    }
}

impl UiInspector for ScriptedDesktop {
    fn inspect<'a>(&'a self, request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
        Box::pin(async move {
            let mut snapshot = guard(&self.snapshot).clone();
            if let Some(bundle) = &request.app_bundle_id {
                if bundle != &snapshot.app_bundle_id {
                    return Err(HarnessError::not_found(format!(
                        "an on-screen application with bundle id {bundle}"
                    )));
                }
            }
            if !request.roles.is_empty() {
                snapshot
                    .elements
                    .retain(|element| request.roles.contains(&element.role));
            }
            let limit = request.max_elements.max(1);
            if snapshot.elements.len() > limit {
                snapshot.elements.truncate(limit);
                snapshot.truncated = true;
            }
            Ok(snapshot)
        })
    }

    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
        Box::pin(async move {
            Ok(guard(&self.snapshot)
                .elements
                .iter()
                .find(|element| element.focused)
                .cloned())
        })
    }
}

impl InputInjector for ScriptedDesktop {
    fn inject<'a>(
        &'a self,
        event: InputEvent,
        display: DisplayInfo,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            self.validate(&event, &display)?;
            guard(&self.injected).push(event);
            Ok(())
        })
    }
}

pub struct SyntheticScreen {
    display: DisplayInfo,
    pixels: Mutex<Frame>,
    windows: Vec<(String, LogicalRect)>,
}

impl SyntheticScreen {
    pub fn new(display: DisplayInfo, fill: [u8; 4]) -> Self {
        Self {
            pixels: Mutex::new(Frame::solid(
                display.pixel_width,
                display.pixel_height,
                fill,
            )),
            display,
            windows: Vec::new(),
        }
    }

    pub fn with_window(mut self, bundle_id: &str, frame: LogicalRect) -> Self {
        self.windows.push((bundle_id.to_string(), frame));
        self
    }

    pub fn paint(&self, region: LogicalRect, rgba: [u8; 4]) {
        let pixels = coords::region_pixels(&self.display, region);
        guard(&self.pixels).fill(pixels, rgba);
    }
}

fn crop(frame: &Frame, rect: PixelRect) -> HarnessResult<Frame> {
    let left = rect.x.max(0) as u32;
    let top = rect.y.max(0) as u32;
    let right = (left + rect.width).min(frame.width);
    let bottom = (top + rect.height).min(frame.height);
    if right <= left || bottom <= top {
        return Err(HarnessError::invalid(format!(
            "crop {rect:?} is outside the frame"
        )));
    }
    let mut rgba = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
    for y in top..bottom {
        let start = (y as usize * frame.width as usize + left as usize) * 4;
        let end = (y as usize * frame.width as usize + right as usize) * 4;
        rgba.extend_from_slice(&frame.rgba[start..end]);
    }
    Frame::new(right - left, bottom - top, rgba)
}

impl FrameSource for SyntheticScreen {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        Ok(vec![self.display])
    }

    fn app_region(&self, bundle_id: &str) -> HarnessResult<LogicalRect> {
        self.windows
            .iter()
            .find(|(bundle, _)| bundle == bundle_id)
            .map(|(_, frame)| *frame)
            .ok_or_else(|| HarnessError::not_found(format!("a visible window of {bundle_id}")))
    }

    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        let native = crop(&guard(&self.pixels), plan.native)?;
        Ok(native.resized(plan.width, plan.height))
    }
}

fn unsupported<T>(feature: &str) -> HarnessResult<T> {
    Err(HarnessError::unsupported(format!(
        "{feature} requires macOS"
    )))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedInspector;

impl UiInspector for UnsupportedInspector {
    fn inspect<'a>(&'a self, _request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
        Box::pin(async move { unsupported("accessibility inspection") })
    }

    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
        Box::pin(async move { unsupported("accessibility inspection") })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedInjector;

impl InputInjector for UnsupportedInjector {
    fn inject<'a>(
        &'a self,
        _event: InputEvent,
        _display: DisplayInfo,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { unsupported("input injection") })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedFrameSource;

impl FrameSource for UnsupportedFrameSource {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        unsupported("screen capture")
    }

    fn app_region(&self, _bundle_id: &str) -> HarnessResult<LogicalRect> {
        unsupported("screen capture")
    }

    fn grab(&self, _plan: &GrabPlan) -> HarnessResult<Frame> {
        unsupported("screen capture")
    }
}

#[derive(Debug)]
pub struct HotkeyGuard;
