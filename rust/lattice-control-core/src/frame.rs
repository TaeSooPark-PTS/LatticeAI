use lattice_harness_api::{HarnessError, HarnessResult};

use crate::coords::PixelRect;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> HarnessResult<Self> {
        let expected = width as usize * height as usize * 4;
        if width == 0 || height == 0 || rgba.len() != expected {
            return Err(HarnessError::invalid(format!(
                "frame {width}x{height} needs {expected} rgba bytes, got {}",
                rgba.len()
            )));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Reads rows of BGRA pixels that are `stride` bytes apart.
    pub fn from_bgra(width: u32, height: u32, stride: usize, bytes: &[u8]) -> HarnessResult<Self> {
        let row = width as usize * 4;
        let enough = (height as usize)
            .checked_mul(stride)
            .is_some_and(|size| stride >= row && row > 0 && bytes.len() >= size);
        if !enough {
            return Err(HarnessError::invalid("a pixel buffer that is too small"));
        }
        let rgba = bytes
            .chunks_exact(stride)
            .take(height as usize)
            .flat_map(|line| line[..row].as_chunks::<4>().0)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
            .collect();
        Self::new(width, height, rgba)
    }

    pub fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        let pixels = width as usize * height as usize;
        Self {
            width,
            height,
            rgba: rgba.iter().copied().cycle().take(pixels * 4).collect(),
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.rgba[offset],
            self.rgba[offset + 1],
            self.rgba[offset + 2],
            self.rgba[offset + 3],
        ]
    }

    pub fn fill(&mut self, rect: PixelRect, rgba: [u8; 4]) {
        let Some((left, top, right, bottom)) = self.clamp(rect) else {
            return;
        };
        for y in top..bottom {
            for x in left..right {
                let offset = (y * self.width as usize + x) * 4;
                self.rgba[offset..offset + 4].copy_from_slice(&rgba);
            }
        }
    }

    fn clamp(&self, rect: PixelRect) -> Option<(usize, usize, usize, usize)> {
        let left = rect.x.max(0) as usize;
        let top = rect.y.max(0) as usize;
        let right = (rect.x + i64::from(rect.width)).clamp(0, i64::from(self.width)) as usize;
        let bottom = (rect.y + i64::from(rect.height)).clamp(0, i64::from(self.height)) as usize;
        (right > left && bottom > top).then_some((left, top, right, bottom))
    }

    pub fn resized(&self, width: u32, height: u32) -> Frame {
        if width == self.width && height == self.height {
            return self.clone();
        }
        let width = width.max(1);
        let height = height.max(1);
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        let sx = f64::from(self.width) / f64::from(width);
        let sy = f64::from(self.height) / f64::from(height);
        for y in 0..height {
            let y0 = (f64::from(y) * sy).floor() as u32;
            let y1 = ((f64::from(y + 1) * sy).ceil() as u32).clamp(y0 + 1, self.height);
            for x in 0..width {
                let x0 = (f64::from(x) * sx).floor() as u32;
                let x1 = ((f64::from(x + 1) * sx).ceil() as u32).clamp(x0 + 1, self.width);
                let mut sums = [0u64; 4];
                for sample_y in y0..y1 {
                    for sample_x in x0..x1 {
                        let pixel = self.pixel(sample_x, sample_y);
                        for channel in 0..4 {
                            sums[channel] += u64::from(pixel[channel]);
                        }
                    }
                }
                let count = u64::from((x1 - x0) * (y1 - y0));
                for sum in sums {
                    rgba.push(((sum + count / 2) / count) as u8);
                }
            }
        }
        Frame {
            width,
            height,
            rgba,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiffConfig {
    pub tile_px: u32,
    pub channel_delta: u8,
    pub changed_fraction: f64,
}

impl Default for DiffConfig {
    fn default() -> Self {
        Self {
            tile_px: 32,
            channel_delta: 24,
            changed_fraction: 0.002,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffReport {
    pub changed_pixels: u64,
    pub total_pixels: u64,
    pub changed_tiles: Vec<PixelRect>,
    pub unchanged: bool,
}

impl DiffReport {
    pub fn fraction(&self) -> f64 {
        if self.total_pixels == 0 {
            return 1.0;
        }
        self.changed_pixels as f64 / self.total_pixels as f64
    }
}

/// A frame as luma and half-size chroma, the form the delta gate compares.
#[derive(Debug, Clone)]
pub struct LumaChroma {
    size: (usize, usize),
    luma: Vec<u8>,
    chroma: Vec<u8>,
}

impl LumaChroma {
    pub fn planes(&self) -> Result<crate::delta::Planes<'_>, crate::delta::PlaneError> {
        crate::delta::Planes::new(
            self.size,
            (&self.luma, self.size.0),
            (&self.chroma, self.size.0.div_ceil(2) * 2),
        )
    }
}

impl From<&Frame> for LumaChroma {
    fn from(frame: &Frame) -> Self {
        let (width, height) = (frame.width as usize, frame.height as usize);
        let pixels = frame.rgba.as_chunks::<4>().0;
        let luma = pixels
            .iter()
            .map(|[r, g, b, _]| {
                ((77 * u32::from(*r) + 150 * u32::from(*g) + 29 * u32::from(*b)) >> 8) as u8
            })
            .collect();
        let mut chroma = Vec::with_capacity(width.div_ceil(2) * height.div_ceil(2) * 2);
        for row in pixels.chunks(width.max(1)).step_by(2) {
            for [r, g, b, _] in row.iter().step_by(2) {
                let (r, g, b) = (i32::from(*r), i32::from(*g), i32::from(*b));
                let blue = ((-43 * r - 85 * g + 128 * b) >> 8) + 128;
                let red = ((128 * r - 107 * g - 21 * b) >> 8) + 128;
                chroma.push(blue.clamp(0, 255) as u8);
                chroma.push(red.clamp(0, 255) as u8);
            }
        }
        Self {
            size: (width, height),
            luma,
            chroma,
        }
    }
}

fn pixel_changed(left: [u8; 4], right: [u8; 4], delta: u8) -> bool {
    left.iter()
        .zip(right)
        .take(3)
        .any(|(a, b)| a.abs_diff(b) > delta)
}

pub fn diff(previous: &Frame, current: &Frame, config: DiffConfig) -> DiffReport {
    let total_pixels = u64::from(current.width) * u64::from(current.height);
    if previous.width != current.width || previous.height != current.height {
        return DiffReport {
            changed_pixels: total_pixels,
            total_pixels,
            changed_tiles: vec![PixelRect {
                x: 0,
                y: 0,
                width: current.width,
                height: current.height,
            }],
            unchanged: false,
        };
    }
    let tile = config.tile_px.max(1);
    let tiles_x = current.width.div_ceil(tile);
    let tiles_y = current.height.div_ceil(tile);
    let mut tile_hits = vec![0u64; tiles_x as usize * tiles_y as usize];
    let mut changed_pixels = 0u64;
    for (index, (left, right)) in previous
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(current.rgba.as_chunks::<4>().0)
        .enumerate()
    {
        if pixel_changed(*left, *right, config.channel_delta) {
            changed_pixels += 1;
            let x = index as u32 % current.width;
            let y = index as u32 / current.width;
            tile_hits[((y / tile) * tiles_x + x / tile) as usize] += (0..3)
                .map(|c| u64::from(left[c].abs_diff(right[c])))
                .sum::<u64>();
        }
    }
    let mut changed_tiles = Vec::new();
    for tile_y in 0..tiles_y {
        let mut run: Option<(u32, u32)> = None;
        for tile_x in 0..=tiles_x {
            let hit = tile_x < tiles_x && {
                let area = (current.width - tile_x * tile).min(tile) as f64
                    * (current.height - tile_y * tile).min(tile) as f64;
                let sum = tile_hits[(tile_y * tiles_x + tile_x) as usize];
                sum > 0 && sum as f64 >= area * 765.0 * config.changed_fraction
            };
            run = match (run, hit) {
                (None, true) => Some((tile_x, tile_x)),
                (Some((start, _)), true) => Some((start, tile_x)),
                (Some((start, end)), false) => {
                    let x = start * tile;
                    let y = tile_y * tile;
                    changed_tiles.push(PixelRect {
                        x: i64::from(x),
                        y: i64::from(y),
                        width: ((end + 1) * tile).min(current.width) - x,
                        height: ((tile_y + 1) * tile).min(current.height) - y,
                    });
                    None
                }
                (None, false) => None,
            };
        }
    }
    let unchanged = changed_tiles.is_empty();
    DiffReport {
        changed_pixels,
        total_pixels,
        changed_tiles,
        unchanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREY: [u8; 4] = [120, 120, 120, 255];

    #[test]
    fn padded_bgra_rows_become_opaque_rgba() {
        let bytes = [1, 2, 3, 0, 9, 9, 4, 5, 6, 0, 9, 9];
        let frame = Frame::from_bgra(1, 2, 6, &bytes).expect("frame");
        assert_eq!(frame.rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
        assert!(Frame::from_bgra(1, 3, 6, &bytes).is_err());
        assert!(Frame::from_bgra(2, 2, 6, &bytes).is_err());
    }

    #[test]
    fn identical_frames_are_unchanged() {
        let frame = Frame::solid(64, 48, GREY);
        let report = diff(&frame, &frame.clone(), DiffConfig::default());
        assert!(report.unchanged);
        assert_eq!(report.changed_pixels, 0);
        assert!(report.changed_tiles.is_empty());
    }

    #[test]
    fn sensor_noise_below_the_channel_delta_is_ignored() {
        let previous = Frame::solid(32, 32, GREY);
        let mut current = previous.clone();
        current.fill(
            PixelRect {
                x: 0,
                y: 0,
                width: 32,
                height: 32,
            },
            [130, 110, 125, 255],
        );
        assert!(diff(&previous, &current, DiffConfig::default()).unchanged);
    }

    #[test]
    fn a_changed_block_is_reported_as_merged_tiles() {
        let previous = Frame::solid(64, 64, GREY);
        let mut current = previous.clone();
        current.fill(
            PixelRect {
                x: 20,
                y: 4,
                width: 20,
                height: 8,
            },
            [0, 0, 0, 255],
        );
        let report = diff(&previous, &current, DiffConfig::default());
        assert!(!report.unchanged);
        assert_eq!(report.changed_pixels, 160);
        assert_eq!(
            report.changed_tiles,
            vec![PixelRect {
                x: 0,
                y: 0,
                width: 64,
                height: 32
            }]
        );
    }

    #[test]
    fn tiny_changes_fall_below_the_fraction_threshold() {
        let previous = Frame::solid(100, 100, GREY);
        let mut current = previous.clone();
        current.fill(
            PixelRect {
                x: 5,
                y: 5,
                width: 1,
                height: 1,
            },
            [255, 0, 0, 255],
        );
        let config = DiffConfig::default();
        let report = diff(&previous, &current, config);
        assert!(report.unchanged);
        assert!(report.fraction() < config.changed_fraction);
        let strict = DiffConfig {
            changed_fraction: 0.0,
            ..config
        };
        assert!(!diff(&previous, &current, strict).unchanged);
    }

    #[test]
    fn resized_frames_differ_and_box_filter_averages() {
        let mut frame = Frame::solid(4, 2, [0, 0, 0, 255]);
        frame.fill(
            PixelRect {
                x: 0,
                y: 0,
                width: 1,
                height: 2,
            },
            [200, 200, 200, 255],
        );
        let small = frame.resized(2, 1);
        assert_eq!(small.pixel(0, 0), [100, 100, 100, 255]);
        assert_eq!(small.pixel(1, 0), [0, 0, 0, 255]);
        assert!(!diff(&frame, &small, DiffConfig::default()).unchanged);
        assert!(Frame::new(2, 2, vec![0; 15]).is_err());
    }
    #[test]
    fn dialog_on_4k() {
        let a = Frame::solid(3840, 2160, GREY);
        let mut b = a.clone();
        b.fill(
            PixelRect {
                x: 13,
                y: 17,
                width: 128,
                height: 128,
            },
            [0; 4],
        );
        let d = diff(&a, &b, DiffConfig::default());
        assert!(d.fraction() < 0.002 && !d.unchanged);
    }

    #[test]
    fn a_frame_converts_to_planes_the_delta_gate_accepts() {
        for (width, height) in [(1, 1), (5, 3), (64, 48)] {
            let grey = LumaChroma::from(&Frame::solid(width, height, [90, 90, 90, 255]));
            assert!(grey.planes().is_ok());
            assert!(grey.luma.iter().all(|y| *y == 90));
            assert!(grey.chroma.iter().all(|c| *c == 128));
        }
        let red = LumaChroma::from(&Frame::solid(2, 2, [255, 0, 0, 255]));
        assert!(red.chroma[1] > 200);
    }
}
