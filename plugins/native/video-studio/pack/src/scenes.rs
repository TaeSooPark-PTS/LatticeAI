//! Finds where one scene ends and the next begins.

use crate::picture::SMALL;

const BINS: usize = 32;
/// Frames on each side that say how much movement is normal here.
const AROUND: usize = 12;

/// What is kept of every frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Trace {
    /// Difference to the frame before, from 0 to 1.
    pub change: f32,
    /// How many fine edges the picture has. A blurred picture has few.
    pub detail: f32,
}

/// Watches frames in order and remembers how much each one changes.
#[derive(Debug, Default)]
pub struct Watcher {
    before: Vec<u8>,
    bins: [f32; BINS],
    pub traces: Vec<Trace>,
}

fn histogram(gray: &[u8]) -> [f32; BINS] {
    let mut bins = [0.0; BINS];
    for value in gray {
        bins[usize::from(*value) * BINS / 256] += 1.0;
    }
    bins.map(|count| count / gray.len().max(1) as f32)
}

impl Watcher {
    pub fn see(&mut self, gray: &[u8]) {
        let bins = histogram(gray);
        let change = if self.before.len() == gray.len() {
            let moved: u32 = gray
                .iter()
                .zip(&self.before)
                .map(|(now, before)| u32::from(now.abs_diff(*before)))
                .sum();
            let moved = moved as f32 / (gray.len() as f32 * 255.0);
            let other: f32 = bins
                .iter()
                .zip(&self.bins)
                .map(|(now, before)| (now - before).abs())
                .sum();
            // WHY: a camera that pans moves every pixel but keeps the brightness, a cut changes both.
            (moved * other / 2.0).sqrt()
        } else {
            0.0
        };
        let edges: u32 = gray
            .chunks(SMALL.0)
            .flat_map(|row| row.windows(2))
            .map(|pair| u32::from(pair[0].abs_diff(pair[1])))
            .sum();
        self.traces.push(Trace {
            change,
            detail: edges as f32 / gray.len().max(1) as f32,
        });
        self.before.clear();
        self.before.extend_from_slice(gray);
        self.bins = bins;
    }
}

/// First frames of all scenes. The first one is always 0.
///
/// `least` is the smallest change that can be a cut. A cut also has to stand out from the movement
/// around it, and `shortest` says how many frames a scene has at least.
pub fn cuts(traces: &[Trace], least: f32, shortest: impl Fn(u64, u64) -> bool) -> Vec<u64> {
    let mut starts = vec![0_u64];
    for (at, trace) in traces.iter().enumerate().skip(1) {
        if trace.change < least {
            continue;
        }
        let from = at.saturating_sub(AROUND).max(1);
        let to = (at + AROUND + 1).min(traces.len());
        let others = (from..to).filter(|place| *place != at);
        let (sum, most, count) = others.fold((0.0_f32, 0.0_f32, 0_u32), |(sum, most, count), i| {
            let change = traces[i].change;
            (sum + change, most.max(change), count + 1)
        });
        let usual = if count == 0 { 0.0 } else { sum / count as f32 };
        if trace.change < usual * 3.0 || (trace.change < most && most - trace.change > least) {
            continue;
        }
        let last = starts.last().copied().unwrap_or(0);
        if shortest(last, at as u64) {
            starts.push(at as u64);
        }
    }
    starts
}

/// The frame that shows a scene best: sharp, still and not at its border.
pub fn shown_best(traces: &[Trace], start: u64, end: u64) -> u64 {
    let margin = (end - start) / 10;
    let middle = start + (end - start) / 2;
    (start + margin..(end - margin).max(start + margin + 1))
        .max_by(|a, b| {
            let score = |at: u64| {
                let trace = traces.get(at as usize).copied().unwrap_or_default();
                trace.detail * (1.0 - trace.change.min(1.0))
            };
            score(*a)
                .total_cmp(&score(*b))
                .then_with(|| b.abs_diff(middle).cmp(&a.abs_diff(middle)))
        })
        .unwrap_or(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        (0..SMALL.1)
            .flat_map(|y| (0..SMALL.0).map(move |x| (x, y)))
            .map(|(x, y)| value(x, y))
            .collect()
    }

    #[test]
    fn cuts_are_found_and_movement_is_not() {
        let mut watcher = Watcher::default();
        for step in 0..60_usize {
            let gray = match step {
                0..20 => frame(|x, y| ((x * 3 + step * 2 + y) % 64) as u8),
                20..45 => frame(|x, y| 150 + ((x + y * 5 + step) % 90) as u8),
                _ => frame(|x, _| if (x + step) % 8 < 4 { 20 } else { 120 }),
            };
            watcher.see(&gray);
        }
        assert_eq!(cuts(&watcher.traces, 0.12, |_, _| true), [0, 20, 45]);
        let long = |start: u64, now: u64| now - start >= 30;
        assert_eq!(cuts(&watcher.traces, 0.12, long), [0, 45]);
    }

    #[test]
    fn a_scene_is_shown_by_a_sharp_frame() {
        let mut traces = vec![Trace::default(); 20];
        traces[1].detail = 9.0;
        traces[7].detail = 5.0;
        assert_eq!(shown_best(&traces, 0, 20), 7);
        assert_eq!(shown_best(&traces, 10, 20), 15);
        assert_eq!(shown_best(&traces, 3, 4), 3);
    }
}
