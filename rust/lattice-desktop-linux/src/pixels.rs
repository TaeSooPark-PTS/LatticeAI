//! Copying rectangles between pictures in memory, blue byte first.

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_harness_api::HarnessResult;

use crate::geometry::overlap;

const PIXEL: usize = 4;

/// Rows without gaps. The fourth byte of a pixel has no fixed meaning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

impl Picture {
    /// A black picture.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            bytes: vec![0; width as usize * height as usize * PIXEL],
        }
    }

    pub fn bounds(&self) -> PixelRect {
        PixelRect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    fn at(&self, x: i64, y: i64) -> usize {
        (y as usize * self.width as usize + x as usize) * PIXEL
    }

    /// Writes rows of exactly `part`, without gaps, to that place.
    pub fn paste(&mut self, part: PixelRect, rows: &[u8]) {
        let row = part.width as usize * PIXEL;
        for (y, line) in (part.y..part.y + i64::from(part.height)).zip(rows.chunks_exact(row)) {
            let start = self.at(part.x, y);
            self.bytes[start..start + row].copy_from_slice(line);
        }
    }

    pub fn blacken(&mut self, part: PixelRect) {
        let row = part.width as usize * PIXEL;
        for y in part.y..part.y + i64::from(part.height) {
            let start = self.at(part.x, y);
            self.bytes[start..start + row].fill(0);
        }
    }

    /// Draws `other` with its first pixel at `place`.
    pub fn draw(&mut self, other: &Self, place: (i64, i64)) {
        let placed = PixelRect {
            x: place.0,
            y: place.1,
            ..other.bounds()
        };
        let Some(seen) = overlap(placed, self.bounds()) else {
            return;
        };
        let row = seen.width as usize * PIXEL;
        for y in seen.y..seen.y + i64::from(seen.height) {
            let from = other.at(seen.x - place.0, y - place.1);
            let to = self.at(seen.x, y);
            self.bytes[to..to + row].copy_from_slice(&other.bytes[from..from + row]);
        }
    }

    /// `part` of the picture, which must lie inside it.
    pub fn frame(&self, part: PixelRect) -> HarnessResult<Frame> {
        let row = part.width as usize * PIXEL;
        let mut rgba = vec![0; row * part.height as usize];
        for (y, line) in (part.y..).zip(rgba.chunks_exact_mut(row.max(PIXEL))) {
            let start = self.at(part.x, y);
            let from = self.bytes[start..start + row].as_chunks::<PIXEL>().0;
            for (to, from) in line.as_chunks_mut::<PIXEL>().0.iter_mut().zip(from) {
                *to = [from[2], from[1], from[0], 255];
            }
        }
        Frame::new(part.width, part.height, rgba)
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
    fn a_pasted_part_changes_only_its_own_pixels() {
        let mut picture = Picture::new(4, 4);
        picture.paste(rect(1, 2, 2, 2), &[9; 16]);
        let frame = picture.frame(picture.bounds()).unwrap();
        assert_eq!(frame.pixel(1, 2), [9, 9, 9, 255]);
        assert_eq!(frame.pixel(2, 3), [9, 9, 9, 255]);
        assert_eq!(frame.pixel(0, 2), [0, 0, 0, 255]);
        assert_eq!(frame.pixel(3, 3), [0, 0, 0, 255]);
    }

    #[test]
    fn a_window_that_hangs_over_the_edge_is_cut() {
        let mut window = Picture::new(3, 3);
        window.paste(window.bounds(), &[7; 36]);
        let mut screen = Picture::new(4, 4);
        screen.draw(&window, (-1, 2));
        screen.draw(&window, (90, 0));
        let frame = screen.frame(rect(1, 1, 3, 3)).unwrap();
        assert_eq!(frame.pixel(0, 1), [7, 7, 7, 255]);
        assert_eq!(frame.pixel(1, 1), [0, 0, 0, 255]);
        assert_eq!(frame.pixel(0, 0), [0, 0, 0, 255]);
    }
}
