//! One shared window with everything that belongs to it: its picture, its
//! program, and the keys and the pointer for it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use lattice_control_core::coords::PixelRect;
use lattice_control_core::grab::sensitive_app;
use lattice_harness_api::computer::DisplayInfo;
use lattice_harness_api::{HarnessError, HarnessResult};

use super::eis::{Act, InputServer};
use super::hud::Badge;
use super::moves::{is_near, Moves};
use super::outputs;
use super::pipewire::{Pictures, Seen};
use super::session::{Agreement, Wanted};
use super::tokens::TokenStore;
use super::window::{self, Picked};
use crate::atspi::Windows;
use crate::caps::{Pointing, WaylandCaps};
use crate::geometry::{self, Pixel};
use crate::process;

const ONLY: u32 = 1;
/// How long the pointer may take to show up in the picture.
const LANDING: Duration = Duration::from_millis(120);
/// One picture of a monitor that shows sixty in a second.
const FRAME: Duration = Duration::from_millis(17);
const TOLERANCE: i64 = 1;
/// So far away that the way back is seen.
const AWAY: i64 = 5;
const TRIES: usize = 3;

pub(super) fn stopped(reason: &str) -> HarnessError {
    HarnessError::denied("input", reason)
}

/// What was learned about the shared window.
#[derive(Default)]
struct Known {
    window: Option<(String, String)>,
    app: Option<String>,
    /// Units of the input server for each pixel, for one size of the picture.
    scale: Option<((u32, u32), f64)>,
    largest: Option<((u32, u32), u32)>,
}

/// An agreement with the person about one window.
pub struct Desk {
    caps: WaylandCaps,
    known: Mutex<Known>,
    windows: Option<Windows>,
    input: Option<InputServer>,
    mapping: Option<String>,
    pictures: Pictures,
    pub(super) moves: Arc<Moves>,
    pub(super) badge: Option<Badge>,
    pub(super) agreement: Agreement,
}

impl Desk {
    /// Asks the person for one window and, where the desktop allows it, for the
    /// keys and the pointer in it. Waits for the answer.
    pub fn open(caps: WaylandCaps, tokens: Arc<dyn TokenStore>) -> HarnessResult<Arc<Self>> {
        use lattice_control_core::action::ActionGrade;
        if !caps.window_picture {
            return Err(HarnessError::unsupported(
                "sharing a single window on this desktop",
            ));
        }
        let badge = Badge::open(caps.overlay);
        let (agreement, granted) = Agreement::ask(
            Wanted {
                input: caps.allows(ActionGrade::A1),
                key: caps.pointing == Pointing::WhileKeyIsHeld,
            },
            tokens,
        )?;
        let moves = Arc::new(Moves::default());
        let heard = moves.clone();
        let pictures = Pictures::open(granted.pictures, granted.window.node, move |place| {
            heard.hear(place)
        })?;
        let input = granted.input.map(InputServer::open).transpose()?;
        let told = moves.clone();
        agreement.ties.when_let_go(move || told.tell());
        if let Some(badge) = &badge {
            badge.when_closed(agreement.end());
        }
        let has_place = granted.window.mapping.is_some();
        let desk = Self {
            caps: caps.granted(input.is_some(), agreement.ties.has_key() && has_place),
            known: Mutex::default(),
            windows: caps.controls.then(Windows::open).and_then(Result::ok),
            input,
            mapping: granted.window.mapping,
            pictures,
            moves,
            badge,
            agreement,
        };
        let _ = desk.picked();
        Ok(Arc::new(desk))
    }

    /// What the person allowed.
    pub fn caps(&self) -> WaylandCaps {
        self.caps
    }

    /// Whether the desktop tells this program when the person presses the
    /// shortcut that stops everything.
    pub fn has_stop_shortcut(&self) -> bool {
        self.agreement.ties.has_stop()
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn check(&self) -> HarnessResult<()> {
        if self.agreement.ties.has_ended() {
            return Err(HarnessError::denied(
                "screen_share",
                "the person ended the sharing",
            ));
        }
        self.pictures.check()
    }

    pub(super) fn pictures(&self) -> &Pictures {
        &self.pictures
    }

    pub(super) fn input(&self) -> HarnessResult<&InputServer> {
        self.input
            .as_ref()
            .ok_or_else(|| stopped("the person shared the window without input"))
    }

    /// The picture of the window, which is all there is to see.
    pub(super) fn display(&self) -> HarnessResult<DisplayInfo> {
        self.check()?;
        let (width, height) = self.pictures.seen().size;
        Ok(geometry::display(
            ONLY,
            PixelRect {
                x: 0,
                y: 0,
                width,
                height,
            },
        ))
    }

    /// The largest scale of the monitors, asked for again when the size of the
    /// window changes, as it does on another monitor.
    fn largest(&self, picture: (u32, u32)) -> u32 {
        if let Some((_, largest)) = self.known().largest.filter(|(size, _)| *size == picture) {
            return largest;
        }
        let largest = outputs::largest_scale();
        self.known().largest = Some((picture, largest));
        largest
    }

    /// Finds the shared window among those that the programs tell about.
    pub(super) fn picked(&self) -> HarnessResult<Picked> {
        self.check()?;
        let shown = self
            .windows
            .as_ref()
            .ok_or_else(|| HarnessError::unsupported("a desktop without accessibility"))?
            .shown()?;
        let picture = self.pictures.seen().size;
        let largest = self.largest(picture);
        let before = self.known().window.clone();
        let picked = window::pick(shown, before.as_ref(), picture, largest)?;
        let mut known = self.known();
        if known.window.is_none() {
            known.window = Some(picked.window.key.clone());
            known.app = Some(process::app_id(picked.window.pid));
        }
        Ok(picked)
    }

    /// The shared window, if it has the focus.
    pub(super) fn front(&self) -> HarnessResult<Picked> {
        let picked = self.picked()?;
        if picked.window.active {
            Ok(picked)
        } else {
            Err(HarnessError::denied(
                "window",
                "the shared window is not in front",
            ))
        }
    }

    /// The shared window, if this process may act on it now.
    pub(super) fn target(&self) -> HarnessResult<Picked> {
        let picked = self.front()?;
        process::check_rights(picked.window.pid)?;
        if sensitive_app(&process::app_id(picked.window.pid)) {
            return Err(stopped(
                "the shared window belongs to a sensitive application",
            ));
        }
        Ok(picked)
    }

    /// The application of the shared window, once it was found.
    pub(super) fn app(&self) -> Option<String> {
        let known = self.known().app.clone();
        known.or_else(|| {
            let _ = self.picked();
            self.known().app.clone()
        })
    }

    /// Sends the pointer to a pixel of the picture without looking.
    fn send_to(&self, at: Pixel, scale: f64) -> HarnessResult<()> {
        let mapping = self
            .mapping
            .as_deref()
            .ok_or_else(|| stopped("the desktop does not say where the shared window is"))?;
        let input = self.input()?;
        let area = input.area(mapping)?;
        let (x, y) = (at.x as f64 / scale, at.y as f64 / scale);
        if !(0.0..area.width).contains(&x) || !(0.0..area.height).contains(&y) {
            return Err(stopped("the target is outside of the shared window"));
        }
        input.send(&[Act::Move(area.x + x, area.y + y)], Some(mapping))
    }

    /// Sends buttons and the wheel to where the pointer is.
    pub(super) fn send_here(&self, acts: &[Act]) -> HarnessResult<()> {
        self.input()?.send(acts, self.mapping.as_deref())
    }

    /// Whether the picture shows the pointer at `at`. It does not while
    /// something else covers the window there.
    pub(super) fn is_at(&self, at: Pixel) -> bool {
        self.pictures
            .seen()
            .pointer
            .is_some_and(|found| is_near(found, at, TOLERANCE))
    }

    /// Sends the pointer to `at` and tells where the picture shows it then. A
    /// picture may miss a move, so one that shows none is asked for again by
    /// a small step.
    fn land(&self, at: Pixel, scale: f64) -> HarnessResult<Option<Pixel>> {
        for round in 0..TRIES {
            let before = self.pictures.seen().moves;
            if round > 0 {
                self.send_to(at.beside(1), scale)?;
            }
            self.send_to(at, scale)?;
            let there = |found: Pixel| is_near(found, at, TOLERANCE);
            let landed = self.pictures.wait(LANDING, |seen| {
                seen.moves != before && seen.pointer.is_some_and(there)
            });
            if landed.is_some() {
                return Ok(Some(at));
            }
            let seen = self.pictures.seen();
            if seen.moves != before {
                return Ok(seen.pointer);
            }
        }
        Ok(self.pictures.seen().pointer)
    }

    /// Makes sure that nothing covers the window at `at`, where the pointer has
    /// just landed. The picture shows the pointer's new place some frames before
    /// the desktop looks what lies there, so the pointer makes a few small steps
    /// that must be seen, the last one at `at`. It is gone from the picture when
    /// the place belongs to another window. A picture may miss a step.
    fn confirm(&self, at: Pixel, scale: f64) -> HarnessResult<()> {
        let gone = |seen: &Seen| seen.pointer.is_none();
        let mut seen_steps = 0;
        for step in [1, 2, 3, 0, 1, 0, 1, 0, 1, 0] {
            let before = self.pictures.seen().moves;
            let frame = Instant::now() + FRAME;
            self.send_to(at.beside(step), scale)?;
            let answer = self.pictures.wait(LANDING, |seen| seen.moves != before);
            seen_steps += usize::from(answer.is_some());
            let rest = frame.saturating_duration_since(Instant::now());
            if self.pictures.wait(rest, gone).is_some() {
                return Err(covered());
            }
            if step == 0 && answer.is_some() && seen_steps >= TRIES {
                return Ok(());
            }
        }
        Err(stopped("the desktop does not tell where the pointer is"))
    }

    /// Moves the pointer on and waits until the picture shows it there.
    pub(super) fn follow_to(&self, at: Pixel) -> HarnessResult<()> {
        let size = self.pictures.seen().size;
        let scale = self
            .known()
            .scale
            .filter(|(own, _)| *own == size)
            .map(|(_, scale)| scale)
            .ok_or_else(|| stopped("the shared window changed its size"))?;
        let found = self.land(at, scale)?.ok_or_else(covered)?;
        if is_near(found, at, TOLERANCE) {
            Ok(())
        } else {
            Err(stopped("the pointer does not follow"))
        }
    }

    /// Moves the pointer to a pixel of the window and makes sure that it came
    /// there. No scale is trusted before the picture has confirmed it.
    pub(super) fn point_at(&self, at: Pixel, picked: &Picked) -> HarnessResult<()> {
        let size = self.pictures.seen().size;
        let learned = self.known().scale.filter(|(own, _)| *own == size);
        let mut scale = learned.map_or(picked.placement.scale, |(_, scale)| scale);
        if self.is_at(at) {
            self.send_to(at.beside(AWAY), scale)?;
            self.pictures.wait(LANDING, |seen| {
                seen.pointer
                    .is_none_or(|found| !is_near(found, at, TOLERANCE))
            });
        }
        for _ in 0..TRIES {
            let found = self.land(at, scale)?.ok_or_else(covered)?;
            if is_near(found, at, TOLERANCE) {
                self.known().scale = Some((size, scale));
                return self.confirm(at, scale);
            }
            scale = window::corrected(scale, at, found).ok_or_else(|| {
                HarnessError::tool(
                    "input_inject",
                    format!(
                        "the pointer stands at ({}, {}) and not at ({}, {})",
                        found.x, found.y, at.x, at.y
                    ),
                    true,
                )
            })?;
        }
        Err(stopped("the pointer does not follow"))
    }

    /// A number that stands for the shared window in this session.
    pub(super) fn number(picked: &Picked) -> u64 {
        let mut hasher = DefaultHasher::new();
        picked.window.key.hash(&mut hasher);
        hasher.finish()
    }
}

fn covered() -> HarnessError {
    stopped("something else covers the target in the shared window")
}
