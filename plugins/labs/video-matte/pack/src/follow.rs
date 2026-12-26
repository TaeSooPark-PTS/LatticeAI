//! Follows a subject from frame to frame, on small pictures.
//!
//! Where the subject was one frame ago and where it was in the frame that was marked by hand say
//! where it should be. Its colors say where it ends. Smoothness between similar pixels settles it.

use std::sync::Arc;

use crate::flow::{flow, sizes, Step};
use crate::plane::{blurred, grown, shrunk, Plane, Size};
use crate::solve::conjugate;

/// Bins of each color.
const BINS: usize = 16;
const TABLE: usize = BINS * BINS * BINS;
/// How far around the subject the background counts fully.
const AROUND: usize = 40;
/// How far the outline may lie from where it is expected.
const REACH: usize = 30;
/// Strength of the outline's wish to run where colors change.
const SMOOTH: f64 = 12.0;
const SURE: f32 = 3.0;
/// How much colors count where they tell the subject apart.
const COLORED: f32 = 2.0;
/// How much they count even where they do not tell it apart by themselves.
const PLAIN: f32 = 0.8;
/// How much the place in the last frame counts, and the place in the marked one.
const BEFORE: f32 = 1.5;
const FIRST: f32 = 1.2;
/// How fast the colors of the subject follow what is seen.
const NEWER: f32 = 0.05;
/// How much a place that nothing in the last frame leads to speaks for the background: what a
/// moving subject uncovers lies behind it.
const BARE: f32 = 0.2;

/// One small picture, ready to be compared with others.
#[derive(Debug)]
pub struct Sight {
    pub size: Size,
    pub rgb: Vec<u8>,
    sizes: Vec<Plane>,
}

impl Sight {
    pub fn new(size: Size, rgb: Vec<u8>) -> Self {
        let sizes = sizes(Plane::gray(size, &rgb));
        Self { size, rgb, sizes }
    }

    fn color(&self, at: usize) -> [f32; 3] {
        [0, 1, 2].map(|channel| f32::from(self.rgb[3 * at + channel]))
    }

    /// How well each pixel fits its place in another picture, from 0 to 1.
    fn fits(&self, other: &Self, steps: &[Step]) -> Vec<f32> {
        let apart: Vec<f32> = steps
            .iter()
            .enumerate()
            .map(|(at, step)| {
                let Some(there) = led(at, *step, self.size) else {
                    return 90.0;
                };
                let there = other.color(there);
                let here = self.color(at);
                let sum: f32 = here.iter().zip(there).map(|(a, b)| (a - b).abs()).sum();
                (sum / 3.0).min(90.0)
            })
            .collect();
        blurred(&apart, self.size, 2)
            .iter()
            .map(|apart| (-(apart / 14.0) * (apart / 14.0)).exp())
            .collect()
    }
}

/// Values of one picture at the places that the steps lead to.
fn fetched(values: &[f32], size: Size, steps: &[Step]) -> Vec<f32> {
    let plane = Plane {
        size,
        data: values.to_vec(),
    };
    steps
        .iter()
        .enumerate()
        .map(|(at, step)| {
            plane.at(
                (at % size.0) as f32 + step[0],
                (at / size.0) as f32 + step[1],
            )
        })
        .collect()
}

/// The pixel that a step leads to.
fn led(at: usize, step: Step, (width, height): Size) -> Option<usize> {
    let x = ((at % width) as f32 + step[0]).round();
    let y = ((at / width) as f32 + step[1]).round();
    let there = x >= 0.0 && y >= 0.0 && x < width as f32 && y < height as f32;
    there.then(|| y as usize * width + x as usize)
}

fn taken(piece: &[usize], steps: &[Step], size: Size) -> Vec<bool> {
    let mut marks = vec![false; steps.len()];
    for at in piece.iter().filter_map(|at| led(*at, steps[*at], size)) {
        marks[at] = true;
    }
    marks
}

/// Marks, from 0 to 1, pixels that the last frame does not lead back to.
fn uncovered(there: &[Step], back: &[Step], size: Size) -> Vec<f32> {
    let marks: Vec<f32> = fetched_steps(back, size, there)
        .iter()
        .zip(there)
        .map(|(back, there)| {
            let apart = (back[0] + there[0]).hypot(back[1] + there[1]);
            let far = there[0].hypot(there[1]);
            ((apart - 1.0 - 0.05 * far) / 2.0).clamp(0.0, 1.0)
        })
        .collect();
    blurred(&marks, size, 1)
}

fn solid(mask: &[bool]) -> Vec<f32> {
    mask.iter()
        .map(|inside| f32::from(u8::from(*inside)))
        .collect()
}

/// How often each color is seen in the subject and around it.
#[derive(Debug, Clone)]
struct Colors([Vec<f32>; 2]);

fn bin(rgb: &[u8; 3]) -> usize {
    rgb.iter().fold(0, |bin, value| {
        bin * BINS + usize::from(*value) * BINS / 256
    })
}

impl Colors {
    fn of(sight: &Sight, mask: &[bool]) -> Self {
        let near = grown(mask, sight.size, AROUND);
        let mut counts = [vec![0.0_f32; TABLE], vec![0.0_f32; TABLE]];
        for ((rgb, inside), near) in sight.rgb.as_chunks::<3>().0.iter().zip(mask).zip(&near) {
            let weight = if *inside || *near { 1.0 } else { 0.05 };
            counts[usize::from(*inside)][bin(rgb)] += weight;
        }
        for counts in &mut counts {
            smooth(counts);
            let sum: f32 = counts.iter().sum::<f32>().max(1.0);
            counts.iter_mut().for_each(|count| *count /= sum);
        }
        Self(counts)
    }

    fn mix(&mut self, newer: &Self, share: f32) {
        for (old, new) in self.0.iter_mut().zip(&newer.0) {
            for (old, new) in old.iter_mut().zip(new) {
                *old += share * (new - *old);
            }
        }
    }

    /// For each color, whether it speaks for the subject (above 0) or against it.
    fn table(&self, fixed: &Self) -> Vec<f32> {
        (0..TABLE)
            .map(|bin| {
                let [out, inside] =
                    [0, 1].map(|side| self.0[side][bin] + fixed.0[side][bin] + 2e-5);
                (inside / out).ln().clamp(-SURE, SURE)
            })
            .collect()
    }
}

/// Lets each color speak for its neighbors as well.
fn smooth(counts: &mut [f32]) {
    for stride in [1, BINS, BINS * BINS] {
        let before = counts.to_vec();
        for (bin, count) in counts.iter_mut().enumerate() {
            let place = bin / stride % BINS;
            let low = if place > 0 { before[bin - stride] } else { 0.0 };
            let high = if place + 1 < BINS {
                before[bin + stride]
            } else {
                0.0
            };
            *count = before[bin] * 0.6 + (low + high) * 0.2;
        }
    }
}

/// Finds the smoothest answer for the open pixels. `pull` says how much each one leans to the
/// subject; the others keep the value they have.
fn settle(sight: &Sight, open: &[bool], pull: &[f32], values: &mut [f32]) {
    let (width, height) = sight.size;
    let places: Vec<usize> = (0..open.len()).filter(|at| open[*at]).collect();
    if places.is_empty() {
        return;
    }
    let mut number = vec![usize::MAX; open.len()];
    for (index, at) in places.iter().enumerate() {
        number[*at] = index;
    }
    let next_to = |at: usize| {
        let (x, y) = (at % width, at / width);
        [
            (x > 0).then(|| at - 1),
            (x + 1 < width).then_some(at + 1),
            (y > 0).then(|| at - width),
            (y + 1 < height).then_some(at + width),
        ]
    };
    let apart = |a: usize, b: usize| -> f64 {
        let (a, b) = (sight.color(a), sight.color(b));
        a.iter()
            .zip(b)
            .map(|(a, b)| f64::from((a - b) * (a - b)))
            .sum()
    };
    let (mut sum, mut count) = (0.0, 0.0);
    for at in &places {
        for next in next_to(*at).into_iter().flatten() {
            sum += apart(*at, next);
            count += 1.0;
        }
    }
    let usual = (sum / f64::max(count, 1.0)).max(4.0);
    let mut diagonal = Vec::with_capacity(places.len());
    let mut right = Vec::with_capacity(places.len());
    let mut links: Vec<[(usize, f64); 4]> = Vec::with_capacity(places.len());
    for at in &places {
        let lean = f64::from(pull[*at]);
        let mut own = lean.abs() + 0.02;
        let mut goal = if lean > 0.0 { lean.abs() } else { 0.0 } + 0.02 * f64::from(values[*at]);
        links.push(next_to(*at).map(|next| {
            let Some(next) = next else {
                return (0, 0.0);
            };
            let weight = SMOOTH * (-apart(*at, next) / (2.0 * usual)).exp() + 0.05;
            own += weight;
            if number[next] == usize::MAX {
                goal += weight * f64::from(values[next]);
                (0, 0.0)
            } else {
                (number[next], weight)
            }
        }));
        diagonal.push(own);
        right.push(goal);
    }
    let mut found: Vec<f64> = places.iter().map(|at| f64::from(values[*at])).collect();
    conjugate(
        |x, out| {
            for (((out, x_here), diagonal), links) in
                out.iter_mut().zip(x).zip(&diagonal).zip(&links)
            {
                let around: f64 = links.iter().map(|(next, weight)| weight * x[*next]).sum();
                *out = diagonal * x_here - around;
            }
        },
        &diagonal,
        &right,
        &mut found,
        1e-3,
        200,
    );
    for (at, found) in places.iter().zip(found) {
        values[*at] = (found as f32).clamp(0.0, 1.0);
    }
}

/// Splits marked pixels into pieces that hang together.
fn pieces(mask: &[bool], (width, _): Size) -> Vec<Vec<usize>> {
    let mut seen = vec![false; mask.len()];
    let mut all = Vec::new();
    for first in 0..mask.len() {
        if !mask[first] || seen[first] {
            continue;
        }
        seen[first] = true;
        let mut piece = vec![first];
        let mut at = 0;
        while let Some(place) = piece.get(at).copied() {
            at += 1;
            let x = place % width;
            let next = [
                (x > 0).then(|| place - 1),
                (x + 1 < width).then_some(place + 1),
                place.checked_sub(width),
                Some(place + width).filter(|below| *below < mask.len()),
            ];
            for next in next.into_iter().flatten() {
                if mask[next] && !seen[next] {
                    seen[next] = true;
                    piece.push(next);
                }
            }
        }
        all.push(piece);
    }
    all
}

/// Removes specks that nothing explains, and fills holes of the same kind. A piece apart from the
/// largest one stays only if the marked frame shows it (`first`) at a place (`to_key`) that the
/// largest one does not have already.
fn tidy(values: &mut [f32], expected: &[f32], (first, to_key): (&[f32], &[Step]), size: Size) {
    for inside in [true, false] {
        let marks: Vec<bool> = values
            .iter()
            .map(|value| (*value > 0.5) == inside)
            .collect();
        let area = marks.iter().filter(|marked| **marked).count();
        let pieces = pieces(&marks, size);
        let largest = pieces.iter().max_by_key(|piece| piece.len());
        let taken = grown(
            &taken(largest.map_or(&[], Vec::as_slice), to_key, size),
            size,
            2,
        );
        let largest = largest.map_or(0, Vec::len);
        for piece in pieces {
            let mean = |values: &[f32]| {
                piece.iter().map(|at| values[*at]).sum::<f32>() / piece.len() as f32
            };
            let hoped = mean(expected);
            let hoped = if inside { hoped } else { 1.0 - hoped };
            let speck = piece.len() * 200 < area && hoped < 0.5;
            let twice = piece
                .iter()
                .filter_map(|at| led(*at, to_key[*at], size))
                .filter(|at| taken[*at])
                .count();
            let stray =
                inside && piece.len() < largest && (mean(first) < 0.3 || 3 * twice > piece.len());
            if speck || stray {
                for at in piece {
                    values[at] = if inside { 0.0 } else { 1.0 };
                }
            }
        }
    }
}

/// What was found in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// Share of the subject in each pixel, from 0 to 1.
    pub soft: Vec<f32>,
    /// The picture changed so much that the subject cannot be followed.
    pub lost: bool,
    /// The outline may be wrong and is worth a look.
    pub unsure: bool,
}

pub struct Follower {
    key: Arc<Sight>,
    key_mask: Vec<f32>,
    fixed: Colors,
    recent: Colors,
    last: Arc<Sight>,
    last_mask: Vec<f32>,
    /// From each pixel of the last frame to its place in the marked one.
    to_key: Vec<Step>,
    /// Where colors tell the subject apart, from 0 to 1.
    told: Vec<f32>,
    lost: bool,
}

impl Follower {
    pub fn new(key: Arc<Sight>, mask: &[bool]) -> Self {
        let fixed = Colors::of(&key, mask);
        let mut follower = Self {
            key_mask: solid(mask),
            recent: fixed.clone(),
            fixed,
            last: Arc::clone(&key),
            last_mask: solid(mask),
            to_key: vec![[0.0; 2]; mask.len()],
            told: Vec::new(),
            lost: false,
            key,
        };
        follower.told = follower.judge(mask);
        follower
    }

    /// How often the colors are right around each pixel of the last frame.
    fn judge(&self, mask: &[bool]) -> Vec<f32> {
        let table = self.recent.table(&self.fixed);
        let right: Vec<f32> = self
            .last
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .zip(mask)
            .map(|(rgb, inside)| {
                let lean = table[bin(rgb)];
                (if *inside { lean } else { -lean } / SURE).clamp(-1.0, 1.0)
            })
            .collect();
        blurred(&right, self.last.size, 12)
            .iter()
            .map(|right| right.clamp(0.0, 1.0))
            .collect()
    }

    pub fn step(&mut self, now: Arc<Sight>) -> Seen {
        let size = now.size;
        if self.lost {
            return self.nothing(size);
        }
        let steps = flow(&now.sizes, &self.last.sizes, None);
        let fits = now.fits(&self.last, &steps);
        let back = flow(&self.last.sizes, &now.sizes, None);
        let bare = uncovered(&steps, &back, size);
        let before = fetched(&self.last_mask, size, &steps);
        let whole = fits.iter().sum::<f32>() / fits.len() as f32;
        let inside = |values: &[f32]| {
            let area: f32 = before.iter().sum::<f32>().max(1.0);
            values.iter().zip(&before).map(|(v, b)| v * b).sum::<f32>() / area
        };
        if whole < 0.35 && inside(&fits) < 0.35 {
            self.lost = true;
            return self.nothing(size);
        }
        let guess = steps
            .iter()
            .zip(fetched_steps(&self.to_key, size, &steps))
            .map(|(step, more)| [step[0] + more[0], step[1] + more[1]])
            .collect();
        let to_key = flow(&now.sizes, &self.key.sizes, Some(guess));
        let key_fits = now.fits(&self.key, &to_key);
        let first = fetched(&self.key_mask, size, &to_key);
        let told = fetched(&self.told, size, &steps);
        let table = self.recent.table(&self.fixed);
        let lean = |share: f32| (share.clamp(0.05, 0.95) / (1.0 - share.clamp(0.05, 0.95))).ln();
        let mut expected = Vec::with_capacity(before.len());
        let mut pull = Vec::with_capacity(before.len());
        for (at, rgb) in now.rgb.as_chunks::<3>().0.iter().enumerate() {
            let known = fits[at] * (1.0 - bare[at]);
            let place = BEFORE * known * lean(before[at]) + FIRST * key_fits[at] * lean(first[at]);
            let share = known * before[at] + key_fits[at] * first[at];
            let least = 0.05 * (1.0 - bare[at]) * before[at];
            expected.push((share + least) / (known + key_fits[at] + 0.05));
            pull.push(place - BARE * bare[at] + COLORED * (told[at] + PLAIN) * table[bin(rgb)]);
        }
        let marks: Vec<bool> = expected.iter().map(|share| *share > 0.5).collect();
        let outer = grown(&marks, size, REACH);
        let inner = shrunk(&marks, size, REACH);
        let doubt: Vec<f32> = fits.iter().zip(&key_fits).map(|(a, b)| a.max(*b)).collect();
        let open: Vec<bool> = (0..marks.len())
            .map(|at| outer[at] && (!inner[at] || doubt[at] < 0.3))
            .collect();
        let mut soft = solid(&marks);
        settle(&now, &open, &pull, &mut soft);
        let shown: Vec<f32> = key_fits.iter().zip(&first).map(|(a, b)| a * b).collect();
        tidy(&mut soft, &expected, (&shown, &to_key), size);
        let mask: Vec<bool> = soft.iter().map(|share| *share > 0.5).collect();
        let area = |mask: &[f32]| mask.iter().sum::<f32>();
        let solid_now = solid(&mask);
        let (old, new) = (area(&self.last_mask), area(&solid_now));
        let unsure = inside(&doubt) < 0.6 || (new - old).abs() > 0.25 * old.max(1.0);
        if new > 0.0 {
            self.recent.mix(&Colors::of(&now, &mask), NEWER);
        }
        self.last = now;
        self.last_mask = solid_now;
        self.to_key = to_key;
        self.told = self.judge(&mask);
        Seen {
            soft,
            lost: new == 0.0,
            unsure,
        }
    }

    fn nothing(&self, size: Size) -> Seen {
        Seen {
            soft: vec![0.0; size.0 * size.1],
            lost: true,
            unsure: true,
        }
    }
}

fn fetched_steps(values: &[Step], size: Size, steps: &[Step]) -> Vec<Step> {
    let [x, y] = [0, 1].map(|side| {
        let plane: Vec<f32> = values.iter().map(|step| step[side]).collect();
        fetched(&plane, size, steps)
    });
    x.into_iter().zip(y).map(|(x, y)| [x, y]).collect()
}

/// A rectangle on the small picture: left, top, right and bottom, the last two outside.
pub type Area = [usize; 4];

/// Finds the subject inside a rectangle, by its colors alone.
pub fn pick(sight: &Sight, area: Area) -> Vec<f32> {
    let width = sight.size.0;
    let [left, top, right, bottom] = area;
    let open: Vec<bool> = (0..sight.size.0 * sight.size.1)
        .map(|at| (left..right).contains(&(at % width)) && (top..bottom).contains(&(at / width)))
        .collect();
    let round = |at: usize| {
        let part = |at: usize, from: usize, to: usize| {
            let half = (to - from) as f32 / 2.0;
            ((at as f32 + 0.5 - from as f32) / half - 1.0).powi(2)
        };
        1.0 - part(at % width, left, right) - part(at / width, top, bottom)
    };
    let mut soft: Vec<f32> = (0..open.len())
        .map(|at| f32::from(u8::from(open[at] && round(at) > 0.0)))
        .collect();
    for _ in 0..8 {
        let mask: Vec<bool> = soft.iter().map(|share| *share > 0.5).collect();
        let colors = Colors::of(sight, &mask);
        let table = colors.table(&colors);
        let pull: Vec<f32> = sight
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
            .map(|(at, rgb)| table[bin(rgb)] + 0.3 * round(at).clamp(-1.0, 1.0))
            .collect();
        settle(sight, &open, &pull, &mut soft);
    }
    let mask: Vec<bool> = soft.iter().map(|share| *share > 0.5).collect();
    let largest = pieces(&mask, sight.size)
        .into_iter()
        .max_by_key(Vec::len)
        .unwrap_or_default();
    let least = largest.len() / 20;
    for piece in pieces(&mask, sight.size) {
        if piece.len() < least {
            piece.iter().for_each(|at| soft[*at] = 0.0);
        }
    }
    soft
}
