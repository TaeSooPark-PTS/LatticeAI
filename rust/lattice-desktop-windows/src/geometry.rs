//! Where a point lies, in the units of the lease and in pixels of the screen.
//!
//! Every monitor starts at its physical corner on the virtual desktop and is
//! as large as its scale makes it. No scale is below one, so two monitors
//! never claim the same logical point, and a point always leads back to the
//! pixel it came from.

use lattice_control_core::coords::{self, PixelRect};
use lattice_harness_api::computer::{DisplayInfo, LogicalPoint, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};

/// Dots per inch at a scale of 100 percent.
pub const BASE_DPI: u32 = 96;
const ABSOLUTE: i64 = 65_536;

/// A pixel of the virtual desktop, which may be negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pixel {
    pub x: i64,
    pub y: i64,
}

/// One monitor as Windows describes it to a program that is aware of its scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Monitor {
    pub id: u32,
    pub bounds: PixelRect,
    pub dpi: u32,
}

impl Monitor {
    pub fn display(&self) -> DisplayInfo {
        let scale_factor = f64::from(self.dpi.max(BASE_DPI)) / f64::from(BASE_DPI);
        DisplayInfo {
            display_id: self.id,
            scale_factor,
            logical: LogicalRect {
                x: self.bounds.x as f64,
                y: self.bounds.y as f64,
                width: f64::from(self.bounds.width) / scale_factor,
                height: f64::from(self.bounds.height) / scale_factor,
            },
            pixel_width: self.bounds.width,
            pixel_height: self.bounds.height,
        }
    }

    fn holds(&self, at: (f64, f64)) -> bool {
        let (left, top) = (self.bounds.x as f64, self.bounds.y as f64);
        at.0 >= left
            && at.1 >= top
            && at.0 < left + f64::from(self.bounds.width)
            && at.1 < top + f64::from(self.bounds.height)
    }

    fn distance(&self, at: (f64, f64)) -> f64 {
        let away = |value: f64, start: i64, size: u32| {
            let start = start as f64;
            (start - value)
                .max(value - (start + f64::from(size)))
                .max(0.0)
        };
        away(at.0, self.bounds.x, self.bounds.width).hypot(away(
            at.1,
            self.bounds.y,
            self.bounds.height,
        ))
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

/// The logical rectangle of `rect`, measured by the monitor under its middle.
/// The middle of the result therefore leads back to the middle of `rect`.
pub fn logical_rect(monitors: &[Monitor], rect: PixelRect) -> Option<LogicalRect> {
    let middle = (
        rect.x as f64 + f64::from(rect.width) / 2.0,
        rect.y as f64 + f64::from(rect.height) / 2.0,
    );
    let owner = monitors
        .iter()
        .find(|monitor| monitor.holds(middle))
        .or_else(|| {
            monitors
                .iter()
                .min_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle)))
        })?;
    let display = owner.display();
    let shrink = |value: i64, origin: i64| {
        origin as f64 + (value.saturating_sub(origin)) as f64 / display.scale_factor
    };
    Some(LogicalRect {
        x: shrink(rect.x, owner.bounds.x),
        y: shrink(rect.y, owner.bounds.y),
        width: f64::from(rect.width) / display.scale_factor,
        height: f64::from(rect.height) / display.scale_factor,
    })
}

/// The smallest rectangle that holds every monitor.
pub fn virtual_desktop(monitors: &[Monitor]) -> Option<PixelRect> {
    let edges = |rect: &PixelRect| {
        (
            rect.x,
            rect.y,
            rect.x + i64::from(rect.width),
            rect.y + i64::from(rect.height),
        )
    };
    let (left, top, right, bottom) = monitors
        .iter()
        .map(|monitor| edges(&monitor.bounds))
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
    Some(PixelRect {
        x: left,
        y: top,
        width: u32::try_from(right - left).ok()?,
        height: u32::try_from(bottom - top).ok()?,
    })
}

/// A pixel as `SendInput` wants it: a share of 65,536 of the virtual desktop,
/// aimed at the middle of the pixel so that neither rounding moves it.
pub fn absolute(desktop: PixelRect, at: Pixel) -> HarnessResult<(i32, i32)> {
    let share = |value: i64, start: i64, size: u32| {
        let size = i64::from(size);
        let offset = value - start;
        if offset < 0 || offset >= size {
            return None;
        }
        i32::try_from((2 * offset + 1) * ABSOLUTE / (2 * size)).ok()
    };
    share(at.x, desktop.x, desktop.width)
        .zip(share(at.y, desktop.y, desktop.height))
        .ok_or_else(|| {
            HarnessError::invalid(format!(
                "pixel ({}, {}) is outside the virtual desktop",
                at.x, at.y
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(id: u32, x: i64, y: i64, (width, height): (u32, u32), dpi: u32) -> Monitor {
        Monitor {
            id,
            bounds: PixelRect {
                x,
                y,
                width,
                height,
            },
            dpi,
        }
    }

    #[test]
    fn a_monitor_keeps_its_corner_and_shrinks_by_its_scale() {
        let display = monitor(2, -3840, 0, (3840, 2160), 192).display();
        assert_eq!(display.scale_factor, 2.0);
        assert_eq!(display.logical.x, -3840.0);
        assert_eq!(display.logical.width, 1920.0);
        let odd = monitor(1, 0, 0, (1920, 1080), 0).display();
        assert_eq!(odd.scale_factor, 1.0);
    }

    #[test]
    fn the_virtual_desktop_holds_every_monitor() {
        let all = [
            monitor(1, 0, 0, (1920, 1080), 96),
            monitor(2, -2560, -200, (2560, 1440), 144),
        ];
        assert_eq!(
            virtual_desktop(&all),
            Some(PixelRect {
                x: -2560,
                y: -200,
                width: 4480,
                height: 1440
            })
        );
        assert_eq!(virtual_desktop(&[]), None);
    }

    #[test]
    fn a_pixel_outside_the_desktop_has_no_share() {
        let desktop = PixelRect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        assert!(absolute(desktop, Pixel { x: 100, y: 0 }).is_err());
        assert!(absolute(desktop, Pixel { x: 0, y: -1 }).is_err());
        assert!(absolute(desktop, Pixel { x: 99, y: 99 }).is_ok());
    }
}
