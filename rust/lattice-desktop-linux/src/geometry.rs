//! Points and rectangles in pixels of the screen.
//!
//! X11 knows only pixels: every program scales itself. A logical point is
//! therefore a pixel, and no scale can move a click.

use lattice_control_core::coords::{self, PixelRect};
use lattice_harness_api::computer::{DisplayInfo, LogicalPoint, LogicalRect};
use lattice_harness_api::HarnessResult;

/// A pixel of the whole screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pixel {
    pub x: i64,
    pub y: i64,
}

impl Pixel {
    pub fn point(self) -> LogicalPoint {
        LogicalPoint {
            x: self.x as f64,
            y: self.y as f64,
        }
    }

    /// A pixel `step` away from this one that is no further out.
    pub fn beside(self, step: i64) -> Self {
        let aside = if self.x >= step { -step } else { step };
        Self {
            x: self.x + aside,
            ..self
        }
    }
}

/// A monitor of `bounds` whose logical units are its pixels.
pub fn display(id: u32, bounds: PixelRect) -> DisplayInfo {
    DisplayInfo {
        display_id: id,
        scale_factor: 1.0,
        logical: logical(bounds),
        pixel_width: bounds.width,
        pixel_height: bounds.height,
    }
}

pub fn logical(rect: PixelRect) -> LogicalRect {
    LogicalRect {
        x: rect.x as f64,
        y: rect.y as f64,
        width: f64::from(rect.width),
        height: f64::from(rect.height),
    }
}

/// The pixel a logical point stands for.
pub fn pixel_of(
    displays: &[DisplayInfo],
    hint: Option<&DisplayInfo>,
    point: LogicalPoint,
) -> HarnessResult<Pixel> {
    let owner = coords::resolve_display(displays, hint, point)?;
    let pixel = coords::to_pixel(&owner, point)?;
    Ok(Pixel {
        x: owner.logical.x as i64 + pixel.x,
        y: owner.logical.y as i64 + pixel.y,
    })
}

/// The part of `a` that lies in `b`.
pub fn overlap(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + i64::from(a.width)).min(b.x + i64::from(b.width));
    let bottom = (a.y + i64::from(a.height)).min(b.y + i64::from(b.height));
    Some(PixelRect {
        x: left,
        y: top,
        width: u32::try_from(right - left).ok().filter(|size| *size > 0)?,
        height: u32::try_from(bottom - top).ok().filter(|size| *size > 0)?,
    })
}

pub fn covers(outer: PixelRect, inner: PixelRect) -> bool {
    overlap(outer, inner) == Some(inner)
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
    fn a_point_on_the_second_monitor_is_its_own_pixel() {
        let displays = [
            display(1, rect(0, 0, 1920, 1080)),
            display(2, rect(1920, -200, 3840, 2160)),
        ];
        let at = Pixel { x: 5000, y: 1900 };
        assert_eq!(pixel_of(&displays, None, at.point()).unwrap(), at);
        assert!(pixel_of(&displays, None, Pixel { x: 10, y: 1500 }.point()).is_err());
    }

    #[test]
    fn rectangles_that_only_touch_do_not_overlap() {
        assert_eq!(overlap(rect(0, 0, 10, 10), rect(10, 0, 10, 10)), None);
        assert_eq!(
            overlap(rect(-5, -5, 10, 10), rect(0, 0, 10, 10)),
            Some(rect(0, 0, 5, 5))
        );
        assert!(covers(rect(0, 0, 10, 10), rect(2, 2, 8, 8)));
        assert!(!covers(rect(0, 0, 10, 10), rect(2, 2, 9, 8)));
    }
}
