//! The arrangement of all displays, and the epoch that ends with it.
//!
//! Every coordinate is only meaningful for the arrangement it was seen in. A
//! [`LayoutTracker`] keeps that arrangement and its [`LayoutEpoch`]. Plugging a
//! display in or out, moving it, changing its scale or switching its space
//! starts a new epoch, and an event chosen under an older one is refused.
//! [`LayoutSignal`] lets a system callback end the epoch from any thread before
//! the new arrangement is even known.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, LogicalPoint, LogicalRect, PixelPoint,
};
use serde::{Deserialize, Serialize};

use crate::coords::{to_pixel, PixelRect};
use crate::permit::Actuator;

/// Largest difference in pixels that rounding a scaled size can explain.
const ROUNDING_PX: f64 = 1.5;
/// Overlap in points that is taken for a shared edge.
const SHARED_EDGE: f64 = 0.5;

/// The places an event touches, in order.
pub fn points(event: &InputEvent) -> Vec<LogicalPoint> {
    match event {
        InputEvent::Click { at, .. }
        | InputEvent::Scroll { at, .. }
        | InputEvent::Move { to: at } => vec![*at],
        InputEvent::Drag { from, to } => vec![*from, *to],
        InputEvent::Type { .. } | InputEvent::Key { .. } | InputEvent::AxAction { .. } => {
            Vec::new()
        }
    }
}

/// Counts arrangements. Two equal epochs mean the same arrangement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LayoutEpoch(u64);

/// One display as it was at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DisplaySnapshot {
    pub display_id: u32,
    pub scale_factor: f64,
    /// Place on the shared desktop in points. The origin can be negative.
    pub logical_rect: LogicalRect,
    /// Place on the shared desktop in pixels.
    pub physical_rect: PixelRect,
    /// The virtual desktop this display shows.
    pub space_id: u64,
}

impl DisplaySnapshot {
    /// Describes a display whose platform reports no pixel origin.
    pub fn from_info(info: &DisplayInfo, space_id: u64) -> Self {
        Self {
            display_id: info.display_id,
            scale_factor: info.scale_factor,
            logical_rect: info.logical,
            physical_rect: PixelRect {
                x: (info.logical.x * info.scale_factor).round() as i64,
                y: (info.logical.y * info.scale_factor).round() as i64,
                width: info.pixel_width,
                height: info.pixel_height,
            },
            space_id,
        }
    }

    pub fn info(&self) -> DisplayInfo {
        DisplayInfo {
            display_id: self.display_id,
            scale_factor: self.scale_factor,
            logical: self.logical_rect,
            pixel_width: self.physical_rect.width,
            pixel_height: self.physical_rect.height,
        }
    }

    fn is_consistent(&self) -> bool {
        let rect = self.logical_rect;
        let finite = [rect.x, rect.y, rect.width, rect.height, self.scale_factor]
            .iter()
            .all(|value| value.is_finite());
        let matches = |points: f64, pixels: u32| {
            (points * self.scale_factor - f64::from(pixels)).abs() <= ROUNDING_PX
        };
        finite
            && self.scale_factor > 0.0
            && rect.width >= 1.0
            && rect.height >= 1.0
            && matches(rect.width, self.physical_rect.width)
            && matches(rect.height, self.physical_rect.height)
    }
}

/// Why a set of displays cannot be used for pointing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutFault {
    NoDisplay,
    DuplicateDisplay(u32),
    /// Size and scale of the display contradict each other.
    InconsistentDisplay(u32),
    /// Two displays claim the same place, so a point would mean both.
    Overlap(u32, u32),
}

/// A checked arrangement in which every point lies on at most one display.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DisplayLayout {
    displays: Vec<DisplaySnapshot>,
}

fn overlap(a: LogicalRect, b: LogicalRect) -> bool {
    let shared = |a: f64, a_size: f64, b: f64, b_size: f64| (a + a_size).min(b + b_size) - a.max(b);
    shared(a.x, a.width, b.x, b.width) > SHARED_EDGE
        && shared(a.y, a.height, b.y, b.height) > SHARED_EDGE
}

impl DisplayLayout {
    pub fn new(mut displays: Vec<DisplaySnapshot>) -> Result<Self, LayoutFault> {
        if displays.is_empty() {
            return Err(LayoutFault::NoDisplay);
        }
        displays.sort_by_key(|display| display.display_id);
        for (index, display) in displays.iter().enumerate() {
            if !display.is_consistent() {
                return Err(LayoutFault::InconsistentDisplay(display.display_id));
            }
            for other in &displays[index + 1..] {
                if other.display_id == display.display_id {
                    return Err(LayoutFault::DuplicateDisplay(display.display_id));
                }
                if overlap(display.logical_rect, other.logical_rect) {
                    return Err(LayoutFault::Overlap(display.display_id, other.display_id));
                }
            }
        }
        Ok(Self { displays })
    }

    pub fn displays(&self) -> &[DisplaySnapshot] {
        &self.displays
    }

    /// The display under `point`, or `None` in a gap between displays.
    pub fn display_at(&self, point: LogicalPoint) -> Option<&DisplaySnapshot> {
        self.displays
            .iter()
            .find(|display| display.logical_rect.contains(point))
    }

    /// Places a point of the shared desktop on its display.
    pub fn normalize(&self, point: LogicalPoint) -> Option<NormalizedPoint> {
        let display = self.display_at(point)?;
        let rect = display.logical_rect;
        Some(NormalizedPoint {
            display_id: display.display_id,
            space_id: display.space_id,
            x: (point.x - rect.x) / rect.width,
            y: (point.y - rect.y) / rect.height,
        })
    }

    /// Turns a normalized point back into points and pixels.
    pub fn locate(&self, point: NormalizedPoint) -> Option<LocatedPoint> {
        let unit = 0.0..1.0;
        let display = self.displays.iter().find(|display| {
            display.display_id == point.display_id && display.space_id == point.space_id
        })?;
        if !unit.contains(&point.x) || !unit.contains(&point.y) {
            return None;
        }
        let rect = display.logical_rect;
        self.pixel_of(LogicalPoint {
            x: rect.x + point.x * rect.width,
            y: rect.y + point.y * rect.height,
        })
        .filter(|place| place.display_id == point.display_id)
    }

    /// Finds the display and the pixel under a point of the shared desktop.
    pub fn pixel_of(&self, point: LogicalPoint) -> Option<LocatedPoint> {
        let display = self.display_at(point)?;
        let local = to_pixel(&display.info(), point).ok()?;
        Some(LocatedPoint {
            display_id: display.display_id,
            logical: point,
            on_display: local,
            on_desktop: PixelPoint {
                x: display.physical_rect.x + local.x,
                y: display.physical_rect.y + local.y,
            },
        })
    }
}

/// A place on one display, from 0 to 1 along each side, whatever its scale.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedPoint {
    pub display_id: u32,
    pub space_id: u64,
    pub x: f64,
    pub y: f64,
}

/// One place in every coordinate system.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocatedPoint {
    pub display_id: u32,
    pub logical: LogicalPoint,
    /// Pixel counted from the corner of its display.
    pub on_display: PixelPoint,
    /// Pixel counted from the origin of the shared desktop.
    pub on_desktop: PixelPoint,
}

/// Why a coordinate is not usable now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutRefusal {
    /// The displays changed after the coordinate was chosen.
    Stale,
    /// The displays are changing and the new arrangement is not known yet.
    Unsettled,
    /// The point lies on no display.
    OffScreen,
    /// The event is not the one that was bound.
    OtherEvent,
}

/// Ends the current epoch from any thread.
#[derive(Debug, Clone)]
pub struct LayoutSignal(Arc<AtomicU64>);

impl LayoutSignal {
    pub fn epoch(&self) -> LayoutEpoch {
        LayoutEpoch(self.0.load(Ordering::Acquire))
    }

    /// Call this as soon as the system announces any change of the displays.
    pub fn invalidate(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    fn is_current(&self, epoch: LayoutEpoch) -> bool {
        self.epoch() == epoch
    }
}

/// Owns the current arrangement.
#[derive(Debug)]
pub struct LayoutTracker {
    signal: LayoutSignal,
    known: Option<(LayoutEpoch, DisplayLayout)>,
}

impl Default for LayoutTracker {
    fn default() -> Self {
        Self::starting_at(0)
    }
}

impl LayoutTracker {
    /// Counts from `first`, so that a process that starts again can make sure
    /// it never repeats an epoch of the one before.
    pub fn starting_at(first: u64) -> Self {
        Self {
            signal: LayoutSignal(Arc::new(AtomicU64::new(first))),
            known: None,
        }
    }

    pub fn signal(&self) -> LayoutSignal {
        self.signal.clone()
    }

    /// Takes in displays that were listed after `listed_at` was read.
    ///
    /// A change that was signalled while the list was being read makes the list
    /// worthless, so it is refused and has to be read again.
    pub fn observe(
        &mut self,
        listed_at: LayoutEpoch,
        layout: DisplayLayout,
    ) -> Result<LayoutEpoch, LayoutRefusal> {
        let settled = self
            .known
            .as_ref()
            .filter(|(epoch, _)| *epoch == listed_at)
            .map(|(_, known)| *known == layout);
        if settled == Some(true) {
            return if self.signal.is_current(listed_at) {
                Ok(listed_at)
            } else {
                Err(LayoutRefusal::Stale)
            };
        }
        let next = LayoutEpoch(listed_at.0 + u64::from(settled.is_some()));
        self.signal
            .0
            .compare_exchange(listed_at.0, next.0, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| LayoutRefusal::Stale)?;
        self.known = Some((next, layout));
        Ok(next)
    }

    /// The arrangement of the current epoch.
    pub fn current(&self) -> Result<(LayoutEpoch, &DisplayLayout), LayoutRefusal> {
        self.known
            .as_ref()
            .filter(|(epoch, _)| self.signal.is_current(*epoch))
            .map(|(epoch, layout)| (*epoch, layout))
            .ok_or(LayoutRefusal::Unsettled)
    }

    /// Ties `event` to the arrangement in which its coordinates were chosen.
    ///
    /// `seen` is the epoch of the screenshot or the element list the event was
    /// derived from.
    pub fn bind(&self, event: &InputEvent, seen: LayoutEpoch) -> Result<BoundEvent, LayoutRefusal> {
        let (epoch, layout) = self.current()?;
        if epoch != seen {
            return Err(LayoutRefusal::Stale);
        }
        let places = points(event)
            .into_iter()
            .map(|point| layout.pixel_of(point).ok_or(LayoutRefusal::OffScreen))
            .collect::<Result<_, _>>()?;
        Ok(BoundEvent {
            event: event.clone(),
            epoch,
            places,
        })
    }
}

/// An event together with the only arrangement it may be performed in.
#[derive(Debug, Clone, PartialEq)]
pub struct BoundEvent {
    event: InputEvent,
    epoch: LayoutEpoch,
    places: Vec<LocatedPoint>,
}

impl BoundEvent {
    pub fn epoch(&self) -> LayoutEpoch {
        self.epoch
    }

    /// Where the event lands, in the order of its points.
    pub fn places(&self) -> &[LocatedPoint] {
        &self.places
    }
}

/// Why a bound event was not performed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError<E> {
    Refused(LayoutRefusal),
    Actuator(E),
}

/// Performs only `bound`, and only while its arrangement lasts.
///
/// It wraps the platform actuator for one [`dispatch`](crate::dispatch). The
/// epoch joins the check before every native event, so a display that is
/// unplugged between the press and the release of a drag stops the drag.
#[derive(Debug)]
pub struct LayoutBound<'a, A: ?Sized> {
    actuator: &'a mut A,
    signal: LayoutSignal,
    bound: BoundEvent,
}

impl<'a, A: Actuator + ?Sized> LayoutBound<'a, A> {
    pub fn new(actuator: &'a mut A, signal: LayoutSignal, bound: BoundEvent) -> Self {
        Self {
            actuator,
            signal,
            bound,
        }
    }
}

impl<A: Actuator + ?Sized> Actuator for LayoutBound<'_, A> {
    type Error = LayoutError<A::Error>;

    fn actuate(
        &mut self,
        event: &InputEvent,
        still_allowed: &dyn Fn() -> bool,
    ) -> Result<(), Self::Error> {
        if *event != self.bound.event {
            return Err(LayoutError::Refused(LayoutRefusal::OtherEvent));
        }
        let (signal, epoch) = (&self.signal, self.bound.epoch);
        if !signal.is_current(epoch) {
            return Err(LayoutError::Refused(LayoutRefusal::Stale));
        }
        self.actuator
            .actuate(event, &|| signal.is_current(epoch) && still_allowed())
            .map_err(LayoutError::Actuator)
    }
}
