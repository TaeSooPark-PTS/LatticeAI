//! Gate, compressor and ducking, worked out as one gain for every millisecond.
//!
//! The whole recording is known, so gains can move before the sound does.

use crate::loudness::{to_db, RATE};

/// Frames per gain value.
pub const STEP: usize = RATE as usize / 1_000;

const GATE_DB: f32 = -18.0;
const COMPRESSOR_THRESHOLD: f32 = -20.0;
const COMPRESSOR_RATIO: f32 = 3.0;
const COMPRESSOR_KNEE: f32 = 8.0;

/// Level of a voice in dB for every millisecond, and what the gate makes of it.
#[derive(Debug, Clone)]
pub struct Gate {
    pub open: Vec<bool>,
    pub gain: Vec<f32>,
    /// Level that opens the gate, or `None` when speech and noise cannot be told apart.
    pub threshold: Option<f32>,
}

/// Mean over `width` neighbours, in dB, from power per millisecond.
pub fn levels(powers: &[f32], width: usize) -> Vec<f32> {
    let half = width / 2;
    let mut sums = Vec::with_capacity(powers.len() + 1);
    let mut sum = 0.0_f64;
    sums.push(sum);
    for power in powers {
        sum += f64::from(*power);
        sums.push(sum);
    }
    (0..powers.len())
        .map(|at| {
            let (from, to) = (at.saturating_sub(half), (at + half + 1).min(powers.len()));
            to_db((sums[to] - sums[from]) / (to - from) as f64) as f32
        })
        .collect()
}

/// Finds the noise between the words and turns it down.
pub fn gate(levels: &[f32]) -> Gate {
    let mut heard: Vec<f32> = levels
        .iter()
        .copied()
        .filter(|level| *level > -90.0)
        .collect();
    heard.sort_by(f32::total_cmp);
    let at = |part: f64| heard.get((heard.len() as f64 * part) as usize).copied();
    let all_open = Gate {
        open: vec![true; levels.len()],
        gain: vec![0.0; levels.len()],
        threshold: None,
    };
    let (Some(noise), Some(speech)) = (at(0.1), at(0.95)) else {
        return all_open;
    };
    if speech - noise < 15.0 {
        return all_open;
    }
    let threshold = noise + 0.45 * (speech - noise);
    let mut is_open = false;
    let raw: Vec<bool> = levels
        .iter()
        .map(|level| {
            is_open = *level > if is_open { threshold - 4.0 } else { threshold };
            is_open
        })
        .collect();
    let open = widen(&raw, 20, 250);
    let targets: Vec<f32> = open
        .iter()
        .map(|open| if *open { 0.0 } else { GATE_DB })
        .collect();
    Gate {
        gain: follow(&targets, 60.0, 4.0),
        open,
        threshold: Some(threshold),
    }
}

/// Gain of the compressor for these levels.
pub fn compress(levels: &[f32]) -> Vec<f32> {
    let targets: Vec<f32> = levels
        .iter()
        .map(|level| {
            let over = level - COMPRESSOR_THRESHOLD;
            let slope = 1.0 / COMPRESSOR_RATIO - 1.0;
            if over <= -COMPRESSOR_KNEE / 2.0 {
                0.0
            } else if over >= COMPRESSOR_KNEE / 2.0 {
                slope * over
            } else {
                slope * (over + COMPRESSOR_KNEE / 2.0).powi(2) / (2.0 * COMPRESSOR_KNEE)
            }
        })
        .collect();
    follow(&targets, 6.0, 120.0)
}

/// Gain that makes room for speech.
pub fn duck(speaking: &[bool], depth: f32) -> Vec<f32> {
    let targets: Vec<f32> = widen(speaking, 250, 600)
        .iter()
        .map(|speaking| if *speaking { -depth } else { 0.0 })
        .collect();
    follow(&targets, 70.0, 300.0)
}

/// Lets every `true` begin earlier and last longer.
fn widen(active: &[bool], before: usize, after: usize) -> Vec<bool> {
    let mut wide = vec![false; active.len()];
    let mut filled = 0;
    for (at, _) in active.iter().enumerate().filter(|(_, active)| **active) {
        let end = (at + after + 1).min(active.len());
        let start = at.saturating_sub(before).max(filled).min(end);
        wide[start..end].fill(true);
        filled = end;
    }
    wide
}

/// Moves towards the targets. The times are those of about two thirds of the way.
fn follow(targets: &[f32], down_ms: f32, up_ms: f32) -> Vec<f32> {
    let part = |ms: f32| 1.0 - (-1.0 / ms).exp();
    let (down, up) = (part(down_ms), part(up_ms));
    let mut value = targets.first().copied().unwrap_or(0.0);
    targets
        .iter()
        .map(|target| {
            value += (target - value) * if *target < value { down } else { up };
            value
        })
        .collect()
}
