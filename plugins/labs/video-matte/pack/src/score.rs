//! How close one matte is to another, counted as the public contests do.

use crate::plane::Size;

/// Share of the picture's diagonal that an outline may be off.
const NEAR: f64 = 0.008;

/// Overlap of two masks, from 0 to 1.
pub fn overlap(found: &[bool], truth: &[bool]) -> f64 {
    let count = |keep: fn(bool, bool) -> bool| {
        found
            .iter()
            .zip(truth)
            .filter(|(a, b)| keep(**a, **b))
            .count() as f64
    };
    let either = count(|a, b| a || b);
    if either == 0.0 {
        1.0
    } else {
        count(|a, b| a && b) / either
    }
}

/// Pixels where a mask ends to the right or below.
fn outline(mask: &[bool], (width, height): Size) -> Vec<bool> {
    (0..mask.len())
        .map(|at| {
            let (x, y) = (at % width, at / width);
            let there = |right: usize, down: usize| {
                let (x, y) = ((x + right).min(width - 1), (y + down).min(height - 1));
                mask[y * width + x]
            };
            let last = x + 1 == width && y + 1 == height;
            !last && [there(1, 0), there(0, 1), there(1, 1)].contains(&!mask[at])
        })
        .collect()
}

fn round_grown(marks: &[bool], (width, height): Size, reach: usize) -> Vec<bool> {
    let widths: Vec<usize> = (0..=reach)
        .map(|down| {
            (0..=reach)
                .rev()
                .find(|x| x * x + down * down <= reach * reach)
                .unwrap_or(0)
        })
        .collect();
    let mut out = vec![false; marks.len()];
    for at in (0..marks.len()).filter(|at| marks[*at]) {
        let (x, y) = (at % width, at / width);
        for row in y.saturating_sub(reach)..(y + reach + 1).min(height) {
            let half = widths[row.abs_diff(y)];
            let row = row * width;
            out[row + x.saturating_sub(half)..row + (x + half + 1).min(width)].fill(true);
        }
    }
    out
}

/// How well two outlines meet, from 0 to 1.
pub fn outlines(found: &[bool], truth: &[bool], size: Size) -> f64 {
    let diagonal = ((size.0 * size.0 + size.1 * size.1) as f64).sqrt();
    let reach = (NEAR * diagonal).ceil() as usize;
    let (found, truth) = (outline(found, size), outline(truth, size));
    let count = |marks: &[bool]| marks.iter().filter(|marked| **marked).count() as f64;
    let met = |marks: &[bool], near: &[bool]| {
        marks.iter().zip(near).filter(|(a, b)| **a && **b).count() as f64
    };
    let (many_found, many_true) = (count(&found), count(&truth));
    let (exact, complete) = match (many_found > 0.0, many_true > 0.0) {
        (false, false) => (1.0, 1.0),
        (false, true) => (1.0, 0.0),
        (true, false) => (0.0, 1.0),
        (true, true) => (
            met(&found, &round_grown(&truth, size, reach)) / many_found,
            met(&truth, &round_grown(&found, size, reach)) / many_true,
        ),
    };
    if exact + complete == 0.0 {
        0.0
    } else {
        2.0 * exact * complete / (exact + complete)
    }
}

/// Sums over a whole video.
#[derive(Debug, Default)]
pub struct Score {
    pub frames: u64,
    overlap: f64,
    outlines: f64,
    apart: f64,
    squares: f64,
    flicker: f64,
    last: Option<[Vec<u8>; 2]>,
}

/// Means over all frames.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Means {
    pub frames: u64,
    /// Overlap of the subject, the J of the contests.
    pub overlap: f64,
    /// Agreement of the outlines, the F of the contests.
    pub outline: f64,
    /// Mean difference of the shares, in thousandths (MAD).
    pub difference: f64,
    /// Mean squared difference, in thousandths (MSE).
    pub squared: f64,
    /// How differently both change from frame to frame, in hundredths (dtSSD).
    pub flicker: f64,
}

impl Score {
    pub fn add(&mut self, found: Vec<u8>, truth: Vec<u8>, size: Size) {
        let masks =
            [&found, &truth].map(|plane| plane.iter().map(|v| *v > 127).collect::<Vec<_>>());
        self.overlap += overlap(&masks[0], &masks[1]);
        self.outlines += outlines(&masks[0], &masks[1], size);
        let pixels = found.len() as f64;
        let apart = |a: u8, b: u8| (f64::from(a) - f64::from(b)) / 255.0;
        let both = || found.iter().zip(&truth).map(|(a, b)| apart(*a, *b));
        self.apart += both().map(f64::abs).sum::<f64>() / pixels;
        self.squares += both().map(|d| d * d).sum::<f64>() / pixels;
        if let Some([found_before, truth_before]) = &self.last {
            let before = found_before
                .iter()
                .zip(truth_before)
                .map(|(a, b)| apart(*a, *b));
            let sum: f64 = both()
                .zip(before)
                .map(|(now, then)| (now - then).powi(2))
                .sum();
            self.flicker += (sum / pixels).sqrt();
        }
        self.frames += 1;
        self.last = Some([found, truth]);
    }

    pub fn means(&self) -> Means {
        let frames = self.frames.max(1) as f64;
        let rounded = |value: f64| (value * 1e4).round() / 1e4;
        Means {
            frames: self.frames,
            overlap: rounded(self.overlap / frames),
            outline: rounded(self.outlines / frames),
            difference: rounded(1e3 * self.apart / frames),
            squared: rounded(1e3 * self.squares / frames),
            flicker: rounded(1e2 * self.flicker / (frames - 1.0).max(1.0)),
        }
    }
}
