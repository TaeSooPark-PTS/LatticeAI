//! Waveform, RGB parade and vectorscope of a picture.

use serde::Serialize;

use crate::color::Space;
use crate::image::Picture;

const LEVELS: usize = 256;
const COLUMNS: usize = 512;
const GAP: usize = 8;
const VECTOR: usize = 512;
const LINE: [u8; 3] = [52, 52, 60];
const TARGET: [u8; 3] = [150, 150, 160];

/// A drawn scope, 8 bits per value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawing {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// Numbers of one channel. All are parts of full scale, except the percentages.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Channel {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    /// Level that 1, 50 and 99 percent of the pixels stay below.
    pub percentiles: [f64; 3],
    /// Percent of pixels at or below black, and at or above white.
    pub clipped_low: f64,
    pub clipped_high: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Statistics {
    pub luma: Channel,
    pub red: Channel,
    pub green: Channel,
    pub blue: Channel,
    /// Mean distance from gray in the vectorscope, as a part of the farthest possible.
    pub mean_saturation: f64,
}

fn luma_of(pixel: [f32; 3], weights: (f32, f32)) -> f32 {
    weights.0 * pixel[0] + (1.0 - weights.0 - weights.1) * pixel[1] + weights.1 * pixel[2]
}

fn chroma_of(pixel: [f32; 3], weights: (f32, f32)) -> (f32, f32) {
    let luma = luma_of(pixel, weights);
    (
        (pixel[2] - luma) / (2.0 * (1.0 - weights.1)),
        (pixel[0] - luma) / (2.0 * (1.0 - weights.0)),
    )
}

pub fn statistics(picture: &Picture, space: Space) -> Statistics {
    let weights = space.luma_weights();
    let count = picture.pixels.len().max(1) as f64;
    let saturation: f64 = picture
        .pixels
        .iter()
        .map(|pixel| {
            let (cb, cr) = chroma_of(*pixel, weights);
            f64::from(cb.hypot(cr))
        })
        .sum();
    let of = |value: &dyn Fn(&[f32; 3]) -> f32| channel(picture.pixels.iter().map(value).collect());
    Statistics {
        luma: of(&|pixel| luma_of(*pixel, weights)),
        red: of(&|pixel| pixel[0]),
        green: of(&|pixel| pixel[1]),
        blue: of(&|pixel| pixel[2]),
        mean_saturation: rounded(saturation / count * 2.0),
    }
}

fn channel(mut values: Vec<f32>) -> Channel {
    let count = values.len().max(1) as f64;
    let mean = values.iter().map(|value| f64::from(*value)).sum::<f64>() / count;
    // WHY: half a 16-bit step, so that rounding in a file does not hide a clipped pixel.
    let edge = 0.5 / 65_535.0;
    values.sort_unstable_by(f32::total_cmp);
    let low = values.partition_point(|value| *value <= edge);
    let high = values.len() - values.partition_point(|value| *value < 1.0 - edge);
    let at = |part: f32| {
        let index = ((values.len().max(1) - 1) as f32 * part).round() as usize;
        rounded(values.get(index).copied().unwrap_or(0.0).into())
    };
    Channel {
        min: at(0.0),
        max: at(1.0),
        mean: rounded(mean),
        percentiles: [at(0.01), at(0.5), at(0.99)],
        clipped_low: rounded(low as f64 / count * 100.0),
        clipped_high: rounded(high as f64 / count * 100.0),
    }
}

fn rounded(value: f64) -> f64 {
    (value * 1_000.0).round() / 1_000.0 + 0.0
}

/// Level over the place across the picture.
pub fn waveform(picture: &Picture, space: Space) -> Drawing {
    let weights = space.luma_weights();
    draw_levels(picture, &[(|_, luma| luma, [200, 235, 200])], weights)
}

/// Waveforms of red, green and blue side by side.
pub fn parade(picture: &Picture, space: Space) -> Drawing {
    let panels: [Panel; 3] = [
        (|pixel, _| pixel[0], [255, 90, 80]),
        (|pixel, _| pixel[1], [90, 235, 100]),
        (|pixel, _| pixel[2], [100, 140, 255]),
    ];
    draw_levels(picture, &panels, space.luma_weights())
}

type Panel = (fn([f32; 3], f32) -> f32, [u8; 3]);

fn draw_levels(picture: &Picture, panels: &[Panel], weights: (f32, f32)) -> Drawing {
    let columns = COLUMNS.min(picture.width);
    let stretch = COLUMNS / columns;
    let panel_width = columns * stretch;
    let width = panels.len() * (panel_width + GAP) + GAP;
    let height = LEVELS + 2 * GAP;
    let mut drawing = Drawing::new(width, height);
    for quarter in 0..=4 {
        let y = GAP + quarter * (LEVELS - 1) / 4;
        (0..width).for_each(|x| drawing.set(x, y, LINE));
    }
    for (number, (value, color)) in panels.iter().enumerate() {
        let mut counts = vec![0_u32; columns * LEVELS];
        for (index, pixel) in picture.pixels.iter().enumerate() {
            let column = index % picture.width * columns / picture.width;
            let level = value(*pixel, luma_of(*pixel, weights)).clamp(0.0, 1.0);
            counts[(level * (LEVELS - 1) as f32).round() as usize * columns + column] += 1;
        }
        let usual = (picture.pixels.len() / columns) as f32;
        let left = GAP + number * (panel_width + GAP);
        for (index, count) in counts.iter().enumerate().filter(|(_, count)| **count > 0) {
            let (column, level) = (index % columns, index / columns);
            let light = brightness(*count, usual);
            for x in 0..stretch {
                let y = GAP + LEVELS - 1 - level;
                drawing.add(left + column * stretch + x, y, *color, light);
            }
        }
    }
    drawing
}

/// Hue as direction and saturation as distance from the middle.
pub fn vectorscope(picture: &Picture, space: Space) -> Drawing {
    let weights = space.luma_weights();
    let mut drawing = Drawing::new(VECTOR, VECTOR);
    let middle = VECTOR as f32 / 2.0;
    let place = |cb: f32, cr: f32| {
        let on = |value: f32| (middle + value * (VECTOR - 16) as f32).clamp(0.0, 511.0) as usize;
        (on(cb), on(-cr))
    };
    for step in 0..2_048 {
        let angle = step as f32 * std::f32::consts::TAU / 2_048.0;
        for radius in [0.25, 0.5] {
            let (x, y) = place(radius * angle.cos(), radius * angle.sin());
            drawing.set(x, y, LINE);
        }
    }
    for step in 0..VECTOR {
        drawing.set(step, VECTOR / 2, LINE);
        drawing.set(VECTOR / 2, step, LINE);
    }
    let bars = [
        [0.75, 0.0, 0.0],
        [0.75, 0.75, 0.0],
        [0.0, 0.75, 0.0],
        [0.0, 0.75, 0.75],
        [0.0, 0.0, 0.75],
        [0.75, 0.0, 0.75],
    ];
    for bar in bars {
        let (cb, cr) = chroma_of(bar, weights);
        let (x, y) = place(cb, cr);
        for side in 0..=12 {
            for (dx, dy) in [(side, 0), (side, 12), (0, side), (12, side)] {
                drawing.set(x + dx - 6, y + dy - 6, TARGET);
            }
        }
    }
    let mut counts = vec![0_u32; VECTOR * VECTOR];
    for pixel in &picture.pixels {
        let (cb, cr) = chroma_of(*pixel, weights);
        let (x, y) = place(cb, cr);
        counts[y * VECTOR + x] += 1;
    }
    let usual = picture.pixels.len() as f32 / 1_000.0;
    for (index, count) in counts.iter().enumerate().filter(|(_, count)| **count > 0) {
        let light = brightness(*count, usual);
        drawing.add(index % VECTOR, index / VECTOR, [215, 240, 215], light);
    }
    drawing
}

/// Rare values stay visible, and frequent ones do not all look the same.
fn brightness(count: u32, usual: f32) -> f32 {
    (0.25 + 0.75 * (count as f32).ln_1p() / usual.max(1.0).ln_1p()).min(1.0)
}

impl Drawing {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: [14, 14, 18].repeat(width * height),
        }
    }

    fn set(&mut self, x: usize, y: usize, color: [u8; 3]) {
        if x < self.width && y < self.height {
            self.data[(y * self.width + x) * 3..][..3].copy_from_slice(&color);
        }
    }

    fn add(&mut self, x: usize, y: usize, color: [u8; 3], light: f32) {
        let at = (y * self.width + x) * 3;
        for (old, new) in self.data[at..at + 3].iter_mut().zip(color) {
            *old = old.saturating_add((f32::from(new) * light) as u8);
        }
    }
}
