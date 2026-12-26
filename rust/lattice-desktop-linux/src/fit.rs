//! Places that a program reports for its controls, moved to where they are.
//!
//! Some toolkits count from the corner of their window and not of the screen,
//! and some count in units that are larger than a pixel.

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::computer::LogicalRect;

use crate::geometry::{covers, logical};

/// Scales are counted in quarters, the whole ones first.
const WHOLE: i64 = 4;
const LARGEST_SCALE: i64 = 4 * WHOLE;
const TOLERANCE: i64 = 2;

/// How to get from what a program reports to pixels of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit(Option<Moved>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Moved {
    from: (i64, i64),
    to: (i64, i64),
    scale: i64,
}

impl Fit {
    /// Compares the window that a program `reported` with the places the
    /// display server knows for it. Without a match no place can be trusted.
    pub fn between(reported: Option<PixelRect>, known: &[PixelRect]) -> Self {
        let Some(window) = reported else {
            return Self(None);
        };
        let same = |size: u32, scale: i64, real: u32| {
            (i64::from(size) * scale - i64::from(real) * WHOLE).abs() <= TOLERANCE * scale
        };
        let whole = (WHOLE..=LARGEST_SCALE).filter(|scale| scale % WHOLE == 0);
        let between = (WHOLE..=LARGEST_SCALE).filter(|scale| scale % WHOLE != 0);
        let scaled = whole
            .chain(between)
            .flat_map(|scale| known.iter().map(move |real| (scale, real)))
            .find(|(scale, real)| {
                same(window.width, *scale, real.width) && same(window.height, *scale, real.height)
            })
            .map(|(scale, real)| Moved {
                from: (window.x, window.y),
                to: (real.x, real.y),
                scale,
            });
        let inside = || {
            known
                .iter()
                .any(|real| covers(*real, window))
                .then_some(Moved {
                    from: (0, 0),
                    to: (0, 0),
                    scale: WHOLE,
                })
        };
        Self(scaled.or_else(inside))
    }

    pub fn apply(&self, place: PixelRect) -> Option<LogicalRect> {
        let moved = self.0?;
        let size = |size: u32| {
            u32::try_from(i64::from(size) * moved.scale / WHOLE)
                .ok()
                .filter(|size| *size > 0)
        };
        Some(logical(PixelRect {
            x: (place.x - moved.from.0) * moved.scale / WHOLE + moved.to.0,
            y: (place.y - moved.from.1) * moved.scale / WHOLE + moved.to.1,
            width: size(place.width)?,
            height: size(place.height)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i64, y: i64, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_window_that_counts_from_itself_is_moved_to_its_place() {
        let known = [rect(100, 50, 800, 600)];
        let fit = Fit::between(Some(rect(0, 0, 800, 600)), &known);
        assert_eq!(
            fit.apply(rect(10, 20, 30, 40)),
            Some(logical(rect(110, 70, 30, 40)))
        );
        let same = Fit::between(Some(known[0]), &known);
        assert_eq!(
            same.apply(rect(110, 70, 30, 40)),
            Some(logical(rect(110, 70, 30, 40)))
        );
    }

    #[test]
    fn large_units_are_turned_into_pixels() {
        let known = [rect(100, 50, 1600, 1200)];
        let fit = Fit::between(Some(rect(50, 25, 800, 600)), &known);
        assert_eq!(
            fit.apply(rect(60, 45, 30, 40)),
            Some(logical(rect(120, 90, 60, 80)))
        );
    }

    #[test]
    fn units_of_one_and_a_half_pixels_are_understood() {
        let known = [rect(10, 20, 1200, 900)];
        let fit = Fit::between(Some(rect(0, 0, 800, 600)), &known);
        assert_eq!(
            fit.apply(rect(100, 40, 30, 20)),
            Some(logical(rect(160, 80, 45, 30)))
        );
    }

    #[test]
    fn a_window_that_matches_nothing_gives_no_places() {
        let known = [rect(100, 50, 800, 600)];
        let elsewhere = Fit::between(Some(rect(0, 0, 500, 100)), &known);
        assert_eq!(elsewhere.apply(rect(1, 1, 1, 1)), None);
        assert_eq!(Fit::between(None, &known).apply(rect(1, 1, 1, 1)), None);
        let within = Fit::between(Some(rect(110, 60, 500, 100)), &known);
        assert!(within.apply(rect(120, 60, 1, 1)).is_some());
    }
}
