use lattice_harness_api::computer::{DisplayInfo, LogicalPoint, LogicalRect, PixelPoint};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelRect {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

pub fn resolve_display(
    displays: &[DisplayInfo],
    hint: Option<&DisplayInfo>,
    point: LogicalPoint,
) -> HarnessResult<DisplayInfo> {
    if let Some(hint) = hint.filter(|display| display.contains(point)) {
        return Ok(*hint);
    }
    displays
        .iter()
        .find(|display| display.contains(point))
        .copied()
        .ok_or_else(|| {
            HarnessError::invalid(format!(
                "point ({}, {}) is not on any display",
                point.x, point.y
            ))
        })
}

pub fn to_pixel(display: &DisplayInfo, point: LogicalPoint) -> HarnessResult<PixelPoint> {
    if !display.contains(point) {
        return Err(HarnessError::invalid(format!(
            "point ({}, {}) is outside display {}",
            point.x, point.y, display.display_id
        )));
    }
    let pixel = display.to_pixels(point);
    Ok(PixelPoint {
        x: pixel.x.clamp(0, i64::from(display.pixel_width.max(1)) - 1),
        y: pixel.y.clamp(0, i64::from(display.pixel_height.max(1)) - 1),
    })
}

pub fn event_point(display: &DisplayInfo, point: LogicalPoint) -> HarnessResult<LogicalPoint> {
    let pixel = to_pixel(display, point)?;
    Ok(display.to_logical(pixel))
}

pub fn clip_to_display(display: &DisplayInfo, region: LogicalRect) -> HarnessResult<LogicalRect> {
    let bounds = display.logical;
    let left = region.x.max(bounds.x);
    let top = region.y.max(bounds.y);
    let right = (region.x + region.width).min(bounds.x + bounds.width);
    let bottom = (region.y + region.height).min(bounds.y + bounds.height);
    if !region.width.is_finite()
        || !region.height.is_finite()
        || right - left < 1.0
        || bottom - top < 1.0
    {
        return Err(HarnessError::invalid(format!(
            "region {region:?} does not overlap display {}",
            display.display_id
        )));
    }
    Ok(LogicalRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

pub fn region_pixels(display: &DisplayInfo, region: LogicalRect) -> PixelRect {
    let origin = display.to_pixels(LogicalPoint {
        x: region.x,
        y: region.y,
    });
    let end = display.to_pixels(LogicalPoint {
        x: region.x + region.width,
        y: region.y + region.height,
    });
    PixelRect {
        x: origin.x,
        y: origin.y,
        width: (end.x - origin.x).max(1) as u32,
        height: (end.y - origin.y).max(1) as u32,
    }
}

pub fn fit_within(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if max_edge == 0 || longest <= max_edge {
        return (width.max(1), height.max(1));
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let scaled = |value: u32| ((f64::from(value) * scale).round() as u32).clamp(1, max_edge);
    (scaled(width), scaled(height))
}

pub fn frame_rect(
    region: LogicalRect,
    frame_width: u32,
    frame_height: u32,
    rect: LogicalRect,
) -> Option<PixelRect> {
    if region.width <= 0.0 || region.height <= 0.0 {
        return None;
    }
    let sx = f64::from(frame_width) / region.width;
    let sy = f64::from(frame_height) / region.height;
    let left = ((rect.x - region.x) * sx).floor().max(0.0);
    let top = ((rect.y - region.y) * sy).floor().max(0.0);
    let right = ((rect.x + rect.width - region.x) * sx)
        .ceil()
        .min(f64::from(frame_width));
    let bottom = ((rect.y + rect.height - region.y) * sy)
        .ceil()
        .min(f64::from(frame_height));
    if right <= left || bottom <= top {
        return None;
    }
    Some(PixelRect {
        x: left as i64,
        y: top as i64,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    })
}

pub fn logical_rect(
    region: LogicalRect,
    frame_width: u32,
    frame_height: u32,
    rect: PixelRect,
) -> LogicalRect {
    let sx = region.width / f64::from(frame_width.max(1));
    let sy = region.height / f64::from(frame_height.max(1));
    LogicalRect {
        x: region.x + rect.x as f64 * sx,
        y: region.y + rect.y as f64 * sy,
        width: f64::from(rect.width) * sx,
        height: f64::from(rect.height) * sy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u32, x: f64, scale: f64) -> DisplayInfo {
        DisplayInfo {
            display_id: id,
            scale_factor: scale,
            logical: LogicalRect {
                x,
                y: 0.0,
                width: 1440.0,
                height: 900.0,
            },
            pixel_width: (1440.0 * scale) as u32,
            pixel_height: (900.0 * scale) as u32,
        }
    }

    #[test]
    fn points_round_trip_at_scale_one_and_two() {
        for scale in [1.0, 2.0] {
            let screen = display(1, 0.0, scale);
            for (x, y) in [(0.0, 0.0), (10.0, 20.0), (720.0, 450.0), (1439.0, 899.0)] {
                let point = LogicalPoint { x, y };
                let pixel = to_pixel(&screen, point).expect("on screen");
                assert_eq!(pixel.x, (x * scale).round() as i64);
                assert_eq!(screen.to_logical(pixel), point);
                assert_eq!(event_point(&screen, point).expect("on screen"), point);
            }
        }
        let retina = display(1, 0.0, 2.0);
        let half = LogicalPoint { x: 719.5, y: 450.5 };
        assert_eq!(
            to_pixel(&retina, half).expect("on screen"),
            PixelPoint { x: 1439, y: 901 }
        );
        assert_eq!(event_point(&retina, half).expect("on screen"), half);
    }

    #[test]
    fn the_display_containing_the_point_wins() {
        let main = display(1, 0.0, 2.0);
        let side = display(2, 1440.0, 1.0);
        let point = LogicalPoint { x: 1500.0, y: 10.0 };
        let chosen = resolve_display(&[main, side], Some(&main), point).expect("found");
        assert_eq!(chosen.display_id, 2);
        assert_eq!(
            to_pixel(&chosen, point).expect("pixel"),
            PixelPoint { x: 60, y: 10 }
        );
        assert!(to_pixel(&main, point).is_err());
        assert!(resolve_display(&[main, side], None, LogicalPoint { x: -5.0, y: 0.0 }).is_err());
    }

    #[test]
    fn regions_clip_scale_and_map_back() {
        let screen = display(1, 0.0, 2.0);
        let clipped = clip_to_display(
            &screen,
            LogicalRect {
                x: 1400.0,
                y: 880.0,
                width: 100.0,
                height: 100.0,
            },
        )
        .expect("overlaps");
        assert_eq!(clipped.width, 40.0);
        let pixels = region_pixels(&screen, clipped);
        assert_eq!((pixels.width, pixels.height), (80, 40));
        assert_eq!(fit_within(3024, 1964, 1024), (1024, 665));
        assert_eq!(fit_within(300, 200, 1024), (300, 200));
        let region = LogicalRect {
            x: 100.0,
            y: 100.0,
            width: 200.0,
            height: 100.0,
        };
        let inner = frame_rect(
            region,
            400,
            200,
            LogicalRect {
                x: 150.0,
                y: 120.0,
                width: 20.0,
                height: 10.0,
            },
        )
        .expect("inside");
        assert_eq!(
            inner,
            PixelRect {
                x: 100,
                y: 40,
                width: 40,
                height: 20
            }
        );
        let back = logical_rect(region, 400, 200, inner);
        assert_eq!(back.x, 150.0);
        assert_eq!(back.height, 10.0);
    }
}
