//! The ring that shows where the assistant points.
//!
//! No desktop on Linux keeps a window out of a picture of the screen, so the
//! ring is painted over in every picture it is in.

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;

use crate::geometry::Pixel;

pub const RADIUS: i64 = 18;
const WIDTH: i64 = 4;
/// Edge of the square window that holds the ring.
pub const EDGE: u32 = (RADIUS * 2 + 1) as u32;

fn on_ring(dx: i64, dy: i64) -> bool {
    let away = dx * dx + dy * dy;
    away <= RADIUS * RADIUS && away > (RADIUS - WIDTH) * (RADIUS - WIDTH)
}

/// The rows of the ring inside its window: line, start and length.
pub fn spans() -> Vec<PixelRect> {
    let edge = i64::from(EDGE);
    let mut spans = Vec::new();
    for y in 0..edge {
        let mut start = None;
        for x in 0..=edge {
            match (start, x < edge && on_ring(x - RADIUS, y - RADIUS)) {
                (None, true) => start = Some(x),
                (Some(from), false) => {
                    spans.push(PixelRect {
                        x: from,
                        y,
                        width: (x - from) as u32,
                        height: 1,
                    });
                    start = None;
                }
                _ => {}
            }
        }
    }
    spans
}

/// Paints the ring around `center` over with the pixels left of it, in a
/// frame whose first pixel is `corner` of the screen.
pub fn erase(frame: &mut Frame, corner: Pixel, center: Pixel) {
    for span in spans() {
        let y = center.y - RADIUS + span.y - corner.y;
        if y < 0 || y >= i64::from(frame.height) {
            continue;
        }
        let start = center.x - RADIUS + span.x - corner.x;
        let row = |x: i64| ((y * i64::from(frame.width) + x) * 4) as usize;
        let first = start.max(0);
        let beside = if first > 0 { row(first - 1) } else { row(0) };
        let color: [u8; 4] = if first > 0 {
            [0, 1, 2, 3].map(|part| frame.rgba[beside + part])
        } else {
            [0, 0, 0, 255]
        };
        for x in first..(start + i64::from(span.width)).min(i64::from(frame.width)) {
            let at = row(x);
            frame.rgba[at..at + 4].copy_from_slice(&color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_hollow_and_fits_its_window() {
        let spans = spans();
        assert!(spans
            .iter()
            .all(|span| span.x + i64::from(span.width) <= i64::from(EDGE)));
        assert!(!on_ring(0, 0));
        assert!(on_ring(RADIUS, 0));
        assert!(!on_ring(RADIUS + 1, 0));
    }

    #[test]
    fn nothing_of_the_ring_is_left_in_a_frame() {
        for center in [(50, 50), (0, 0), (99, 40), (-5, 97)] {
            let plain = Frame::solid(100, 100, [10, 20, 30, 255]);
            let mut frame = plain.clone();
            let center = Pixel {
                x: 1000 + center.0,
                y: 500 + center.1,
            };
            let corner = Pixel { x: 1000, y: 500 };
            for span in spans() {
                for x in span.x..span.x + i64::from(span.width) {
                    let (x, y) = (
                        center.x - RADIUS + x - corner.x,
                        center.y - RADIUS + span.y - corner.y,
                    );
                    if (0..100).contains(&x) && (0..100).contains(&y) {
                        let at = ((y * 100 + x) * 4) as usize;
                        frame.rgba[at..at + 4].copy_from_slice(&[255, 0, 255, 255]);
                    }
                }
            }
            erase(&mut frame, corner, center);
            assert!(!frame
                .rgba
                .chunks(4)
                .any(|pixel| pixel == [255, 0, 255, 255]));
        }
    }
}
