//! Reads the numbers that stand in the gaps of contours. A number that is not clear stays unread.

use crate::ink::{Mask, Piece};

const WIDE: usize = 14;
const HIGH: usize = 18;
type Shape = [f32; WIDE * HIGH];
type Stroke = &'static [(f32, f32)];

/// The strokes of the digits in a box that is 6 wide and 10 high, in the usual ways to write them.
const DIGITS: &[(u8, &[Stroke])] = &[
    (
        0,
        &[&[
            (3.0, 0.0),
            (5.0, 1.0),
            (6.0, 3.5),
            (6.0, 6.5),
            (5.0, 9.0),
            (3.0, 10.0),
            (1.0, 9.0),
            (0.0, 6.5),
            (0.0, 3.5),
            (1.0, 1.0),
            (3.0, 0.0),
        ]],
    ),
    (1, &[&[(0.0, 2.0), (2.5, 0.0), (2.5, 10.0)]]),
    (
        1,
        &[
            &[(0.0, 2.0), (2.5, 0.0), (2.5, 10.0)],
            &[(0.0, 10.0), (5.0, 10.0)],
        ],
    ),
    (1, &[&[(0.0, 0.0), (0.0, 10.0)]]),
    (
        2,
        &[&[
            (0.2, 2.2),
            (1.2, 0.5),
            (3.0, 0.0),
            (5.0, 0.7),
            (5.8, 2.6),
            (5.0, 4.8),
            (0.0, 10.0),
            (6.0, 10.0),
        ]],
    ),
    (
        3,
        &[&[
            (0.2, 1.5),
            (1.4, 0.3),
            (3.0, 0.0),
            (4.8, 0.6),
            (5.6, 2.4),
            (4.7, 4.2),
            (2.6, 4.8),
            (4.9, 5.5),
            (6.0, 7.3),
            (5.0, 9.3),
            (3.0, 10.0),
            (1.0, 9.6),
            (0.0, 8.2),
        ]],
    ),
    (
        3,
        &[&[
            (0.4, 0.0),
            (5.6, 0.0),
            (2.6, 4.2),
            (4.9, 5.0),
            (6.0, 7.0),
            (5.0, 9.3),
            (3.0, 10.0),
            (0.0, 8.8),
        ]],
    ),
    (4, &[&[(4.6, 10.0), (4.6, 0.0), (0.0, 7.0), (6.4, 7.0)]]),
    (
        4,
        &[
            &[(1.2, 0.0), (0.0, 6.5), (6.0, 6.5)],
            &[(4.6, 3.0), (4.6, 10.0)],
        ],
    ),
    (
        5,
        &[&[
            (5.4, 0.0),
            (0.9, 0.0),
            (0.5, 4.6),
            (3.0, 3.7),
            (5.2, 4.6),
            (6.0, 6.7),
            (5.0, 9.2),
            (2.8, 10.0),
            (0.0, 9.0),
        ]],
    ),
    (
        6,
        &[&[
            (5.6, 1.2),
            (4.4, 0.2),
            (3.0, 0.0),
            (1.2, 1.0),
            (0.2, 3.6),
            (0.0, 6.6),
            (1.0, 9.2),
            (3.0, 10.0),
            (5.0, 9.2),
            (6.0, 6.9),
            (5.0, 4.6),
            (3.0, 3.9),
            (1.0, 4.7),
            (0.0, 6.6),
        ]],
    ),
    (7, &[&[(0.0, 0.0), (6.0, 0.0), (3.6, 4.5), (2.2, 10.0)]]),
    (
        8,
        &[
            &[
                (3.0, 0.0),
                (4.8, 0.7),
                (5.5, 2.4),
                (4.6, 4.2),
                (3.0, 4.7),
                (1.4, 4.2),
                (0.5, 2.4),
                (1.2, 0.7),
                (3.0, 0.0),
            ],
            &[
                (3.0, 4.7),
                (5.0, 5.4),
                (6.0, 7.3),
                (5.0, 9.3),
                (3.0, 10.0),
                (1.0, 9.3),
                (0.0, 7.3),
                (1.0, 5.4),
                (3.0, 4.7),
            ],
        ],
    ),
    (
        9,
        &[&[
            (0.4, 8.8),
            (1.6, 9.8),
            (3.0, 10.0),
            (4.8, 9.0),
            (5.8, 6.4),
            (6.0, 3.4),
            (5.0, 0.8),
            (3.0, 0.0),
            (1.0, 0.8),
            (0.0, 3.1),
            (1.0, 5.4),
            (3.0, 6.1),
            (5.0, 5.3),
            (6.0, 3.4),
        ]],
    ),
];

/// A number that stands on the map.
#[derive(Debug, Clone, PartialEq)]
pub struct Number {
    /// Middle of the number in pixels.
    pub at: (f64, f64),
    /// Height of its digits in pixels.
    pub size: f64,
    /// The value, when every digit was clear.
    pub value: Option<u32>,
    /// How clear its digits are, from 0 to 1.
    pub clear: f64,
    digits: u32,
    pieces: Vec<usize>,
}

fn normal(mut shape: Shape) -> Shape {
    let middle = shape.iter().sum::<f32>() / shape.len() as f32;
    for value in &mut shape {
        *value -= middle;
    }
    let long = shape.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
    for value in &mut shape {
        *value /= long;
    }
    shape
}

/// Spreads the ink a little, so that a shape next to its place still counts.
fn soft(shape: &Shape) -> Shape {
    let mut out = [0.0; WIDE * HIGH];
    for y in 0..HIGH {
        for x in 0..WIDE {
            let mut sum = 0.0;
            for (dy, part) in [(0, 0.25), (1, 0.5), (2, 0.25)] {
                for (dx, share) in [(0, 0.25), (1, 0.5), (2, 0.25)] {
                    let (row, column) = (y + dy, x + dx);
                    if row >= 1 && column >= 1 && row <= HIGH && column <= WIDE {
                        sum += shape[(row - 1) * WIDE + column - 1] * part * share;
                    }
                }
            }
            out[y * WIDE + x] = sum;
        }
    }
    out
}

/// All digits as a pen of this width draws them, narrow and wide.
fn drawn_digits(pen: f32) -> Vec<(u8, Shape)> {
    DIGITS
        .iter()
        .flat_map(|(value, strokes)| {
            [0.88, 1.04, 1.22].map(|wide| (*value, drawn(strokes, pen, wide)))
        })
        .collect()
}

/// Draws a digit with a pen of this width. The height of a digit is 1.
fn drawn(strokes: &[Stroke], pen: f32, wide: f32) -> Shape {
    let points = || strokes.iter().flat_map(|stroke| stroke.iter());
    let left = points().map(|p| p.0).fold(f32::MAX, f32::min);
    let right = points().map(|p| p.0).fold(f32::MIN, f32::max);
    let scale = (1.0 - pen) / 10.0;
    let middle = (left + right) / 2.0;
    let mut shape = [0.0; WIDE * HIGH];
    for (index, value) in shape.iter_mut().enumerate() {
        let x = ((index % WIDE) as f32 + 0.5 - WIDE as f32 / 2.0) / HIGH as f32;
        let y = ((index / WIDE) as f32 + 0.5) / HIGH as f32;
        let near = strokes
            .iter()
            .flat_map(|stroke| stroke.windows(2))
            .map(|pair| {
                let at = |p: (f32, f32)| ((p.0 - middle) * scale * wide, p.1 * scale + pen / 2.0);
                let (a, b) = (at(pair[0]), at(pair[1]));
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let long = dx * dx + dy * dy;
                let part = (((x - a.0) * dx + (y - a.1) * dy) / long.max(1e-9)).clamp(0.0, 1.0);
                (x - a.0 - dx * part).hypot(y - a.1 - dy * part)
            })
            .fold(f32::MAX, f32::min);
        *value = ((pen / 2.0 - near) * HIGH as f32 / 1.6 + 0.5).clamp(0.0, 1.0);
    }
    normal(soft(&shape))
}

/// Ink of a number after it was turned upright. Its top is at 0.
struct Upright {
    ink: Vec<(f64, f64)>,
    wide: f64,
    high: f64,
}

fn upright(pixels: &[(f64, f64)], (cos, sin): (f64, f64)) -> Upright {
    let mut ink: Vec<(f64, f64)> = pixels
        .iter()
        .map(|(x, y)| (x * cos + y * sin, y * cos - x * sin))
        .collect();
    let least = |k: fn(&(f64, f64)) -> f64| ink.iter().map(k).fold(f64::MAX, f64::min);
    let (left, top) = (least(|p| p.0), least(|p| p.1));
    let (mut wide, mut high) = (0.0_f64, 0.0_f64);
    for place in &mut ink {
        *place = (place.0 - left, place.1 - top);
        wide = wide.max(place.0 + 1.0);
        high = high.max(place.1 + 1.0);
    }
    ink.sort_by(|a, b| a.0.total_cmp(&b.0));
    Upright { ink, wide, high }
}

impl Upright {
    /// Puts the ink between two columns into the box of a digit. Also tells its width.
    fn part(&self, from: f64, to: f64) -> Option<(Shape, f64)> {
        let start = self.ink.partition_point(|p| p.0 < from);
        let end = self.ink.partition_point(|p| p.0 < to);
        let ink = self.ink.get(start..end)?;
        let (left, right) = (ink.first()?.0, ink.last()?.0);
        let middle = (left + right) / 2.0;
        let top = ink.iter().map(|p| p.1).fold(f64::MAX, f64::min);
        let bottom = ink.iter().map(|p| p.1).fold(f64::MIN, f64::max) + 1.0;
        if bottom - top < self.high * 0.75 {
            return None;
        }
        let unit = (bottom - top) / HIGH as f64;
        let mut shape = [0.0; WIDE * HIGH];
        let spread = (0.5 / unit).max(0.5);
        let reach = spread.ceil() as i32;
        for (x, y) in ink {
            let column = (x - middle) / unit + WIDE as f64 / 2.0 - 0.5;
            let row = (y - top + 0.5) / unit - 0.5;
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (c, r) = (column.round() + f64::from(dx), row.round() + f64::from(dy));
                    if c < 0.0 || r < 0.0 || c >= WIDE as f64 || r >= HIGH as f64 {
                        continue;
                    }
                    let part = (1.0 - (c - column).abs() / (spread + 0.5)).max(0.0)
                        * (1.0 - (r - row).abs() / (spread + 0.5)).max(0.0);
                    shape[r as usize * WIDE + c as usize] += part as f32;
                }
            }
        }
        let full = shape.iter().copied().fold(0.0, f32::max).max(1e-6) * 0.6;
        for value in &mut shape {
            *value = (*value / full).min(1.0);
        }
        Some((normal(soft(&shape)), right - left + 1.0))
    }

    /// Columns where one digit may end, because there is little ink in them.
    fn cuts(&self) -> Vec<f64> {
        let mut ink = vec![0_u32; self.wide.ceil() as usize + 1];
        for (x, _) in &self.ink {
            ink[*x as usize] += 1;
        }
        let few = f64::from(ink.iter().copied().max().unwrap_or(0)) * 0.55;
        let mut cuts = vec![0.0];
        let mut x = 1;
        while x + 1 < ink.len() {
            let start = x;
            while x + 1 < ink.len() && ink[x + 1] == ink[start] {
                x += 1;
            }
            let after = ink.get(x + 1).copied().unwrap_or(0);
            if ink[start] < ink[start - 1] && ink[start] < after && f64::from(ink[start]) <= few {
                cuts.push((start + x) as f64 / 2.0 + 0.5);
            }
            x += 1;
        }
        cuts.push(self.wide + 1.0);
        cuts
    }

    /// The digits that explain the ink best: the value, how clear it is, and whether it is sure.
    fn digits(&self, known: &[(u8, Shape)]) -> Option<(u32, f64, bool, u32)> {
        #[derive(Clone, Copy)]
        struct Way {
            sum: f64,
            count: u32,
            value: u32,
            sure: bool,
        }
        let cuts = self.cuts();
        let mut best: Vec<Option<Way>> = vec![None; cuts.len()];
        best[0] = Some(Way {
            sum: 0.0,
            count: 0,
            value: 0,
            sure: true,
        });
        for to in 1..cuts.len() {
            for from in (0..to).rev() {
                let room = cuts[to] - cuts[from];
                if room > self.high * 1.05 {
                    break;
                }
                let Some(before) = best[from] else {
                    continue;
                };
                if room < self.high * 0.12 || before.count >= 5 {
                    continue;
                }
                let Some((shape, wide)) = self.part(cuts[from], cuts[to]) else {
                    continue;
                };
                if wide > self.high * 0.95 {
                    continue;
                }
                let (digit, same, lead) = digit(&shape, known);
                let sum = before.sum + same * wide.max(self.high * 0.3) - self.high * 0.13;
                if best[to].is_none_or(|other| sum > other.sum) {
                    best[to] = Some(Way {
                        sum,
                        count: before.count + 1,
                        value: before.value * 10 + u32::from(digit),
                        sure: before.sure && same >= LEAST_SAME && lead >= LEAST_LEAD,
                    });
                }
            }
        }
        let way = best.last().copied().flatten()?;
        let clear = way.sum / self.wide;
        Some((way.value, clear, way.sure && way.count >= 2, way.count))
    }
}

/// The digit that a piece shows, and by how much it beats the next one.
fn digit(shape: &Shape, known: &[(u8, Shape)]) -> (u8, f64, f64) {
    let mut best = [(-1.0_f32, 0); 10];
    for (value, other) in known {
        let same: f32 = shape.iter().zip(other).map(|(a, b)| a * b).sum();
        let held = &mut best[usize::from(*value)];
        if same > held.0 {
            *held = (same, *value);
        }
    }
    best.sort_by(|a, b| b.0.total_cmp(&a.0));
    (
        best[0].1,
        f64::from(best[0].0),
        f64::from(best[0].0 - best[1].0),
    )
}

const LEAST_SAME: f64 = 0.7;
const LEAST_LEAD: f64 = 0.03;

/// Finds the groups of pieces that look like numbers, and reads them.
pub fn numbers(mask: &Mask, pieces: &[Piece], stroke: f64) -> Vec<Number> {
    let room = (stroke * 1.2 + 2.0).ceil() as i32;
    let solid: Vec<usize> = (0..pieces.len())
        .filter(|k| {
            let piece = &pieces[*k];
            f64::from(piece.longest()) >= (stroke * 2.2).max(7.0)
        })
        .collect();
    let cell = pieces.iter().map(Piece::longest).max().unwrap_or(1) + room;
    let key = |piece: &Piece| (piece.left / cell, piece.top / cell);
    let mut near = std::collections::HashMap::<(i32, i32), Vec<usize>>::new();
    for index in &solid {
        near.entry(key(&pieces[*index])).or_default().push(*index);
    }
    let mut taken = vec![false; pieces.len()];
    let mut found = Vec::new();
    for start in &solid {
        if taken[*start] {
            continue;
        }
        let mut members = vec![*start];
        taken[*start] = true;
        let mut next = 0;
        while next < members.len() {
            let one = &pieces[members[next]];
            next += 1;
            let (cx, cy) = key(one);
            for (dx, dy) in crate::ink::AROUND.into_iter().chain([(0, 0)]) {
                for other in near.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    let two = &pieces[*other];
                    let apart = (two.left - one.right)
                        .max(one.left - two.right)
                        .max(two.top - one.bottom)
                        .max(one.top - two.bottom);
                    let (a, b) = (f64::from(one.longest()), f64::from(two.longest()));
                    if !taken[*other]
                        && apart <= room.max((a.min(b) * 0.3) as i32)
                        && a.max(b) / a.min(b) < 3.4
                    {
                        taken[*other] = true;
                        members.push(*other);
                    }
                }
            }
        }
        found.push(members);
    }
    let bits: Vec<usize> = (0..pieces.len())
        .filter(|k| {
            let piece = &pieces[*k];
            f64::from(piece.longest()) < (stroke * 2.2).max(7.0) && piece.pixels.len() >= 3
        })
        .collect();
    let mut loose = std::collections::HashMap::<(i32, i32), Vec<usize>>::new();
    for index in bits {
        loose.entry(key(&pieces[index])).or_default().push(index);
    }
    for members in found.iter_mut().filter(|members| members.len() <= 6) {
        for k in 0..members.len() {
            let one = &pieces[members[k]];
            let (cx, cy) = key(one);
            for (dx, dy) in crate::ink::AROUND.into_iter().chain([(0, 0)]) {
                for other in loose.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    let two = &pieces[*other];
                    let apart = (two.left - one.right)
                        .max(one.left - two.right)
                        .max(two.top - one.bottom)
                        .max(one.top - two.bottom);
                    if !taken[*other] && apart <= 3 {
                        taken[*other] = true;
                        members.push(*other);
                    }
                }
            }
        }
    }
    let mut known = Drawn::new();
    found
        .into_iter()
        .filter_map(|members| {
            let whole = attempt(mask, pieces, &members, stroke, &mut known);
            if whole.as_ref().is_some_and(|number| number.value.is_some()) {
                return whole;
            }
            let mut sizes: Vec<i32> = members.iter().map(|k| pieces[*k].longest()).collect();
            sizes.sort_unstable();
            let usual = f64::from(sizes[sizes.len() / 2]);
            let kept: Vec<usize> = members
                .iter()
                .copied()
                .filter(|k| f64::from(pieces[*k].longest()) <= usual * 1.4)
                .collect();
            if kept.len() == members.len() {
                return whole;
            }
            attempt(mask, pieces, &kept, stroke, &mut known)
                .filter(|number| number.value.is_some())
                .or(whole)
        })
        .collect()
}

type Drawn = std::collections::HashMap<usize, Vec<(u8, Shape)>>;

fn attempt(
    mask: &Mask,
    pieces: &[Piece],
    members: &[usize],
    stroke: f64,
    known: &mut Drawn,
) -> Option<Number> {
    let around = |one: &Piece, two: &Piece| {
        let (x, y) = two.middle();
        let inside = f64::from(one.left) < x && x < f64::from(one.right);
        inside && f64::from(one.top) < y && y < f64::from(one.bottom)
    };
    let rings = members.iter().any(|one| {
        members.iter().any(|two| {
            let (one, two) = (&pieces[*one], &pieces[*two]);
            one.longest() > two.longest()
                && f64::from(two.longest()) > stroke * 2.2
                && around(one, two)
                && one.left < two.left
                && one.right > two.right
                && one.top < two.top
                && one.bottom > two.bottom
        })
    });
    if members.len() > 16 || rings {
        return None;
    }
    let ink: Vec<(f64, f64)> = members
        .iter()
        .flat_map(|k| &pieces[*k].pixels)
        .map(|index| {
            let (x, y) = mask.place(*index as usize);
            (f64::from(x), f64::from(y))
        })
        .collect();
    let count = ink.len() as f64;
    let edges = members
        .iter()
        .flat_map(|k| &pieces[*k].pixels)
        .map(|index| {
            let (x, y) = mask.place(*index as usize);
            [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .filter(|(dx, dy)| !mask.get(x + dx, y + dy))
                .count()
        })
        .sum::<usize>() as f64;
    let pen = 2.0 * count / edges.max(1.0) * 1.25;
    let middle = (
        ink.iter().map(|p| p.0).sum::<f64>() / count,
        ink.iter().map(|p| p.1).sum::<f64>() / count,
    );
    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
    for (x, y) in &ink {
        let (dx, dy) = (x - middle.0, y - middle.1);
        xx += dx * dx;
        xy += dx * dy;
        yy += dy * dy;
    }
    let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
    let mut best: Option<Number> = None;
    for half in [0.0, std::f64::consts::PI] {
        for lean in [0.0, -0.07, 0.07, -0.14, 0.14, -0.21, 0.21] {
            let turn = angle + half + lean;
            let way = (turn.cos(), turn.sin());
            let text = upright(&ink, way);
            let share = text.wide / text.high;
            if text.high < 8.0 || !(0.85..=4.6).contains(&share) || text.high < stroke * 2.8 {
                continue;
            }
            let level = ((pen / text.high * 50.0).round() as usize).clamp(3, 14);
            let shapes = known
                .entry(level)
                .or_insert_with(|| drawn_digits(level as f32 / 50.0));
            let Some((value, clear, sure, digits)) = text.digits(shapes) else {
                continue;
            };
            if lean == 0.0 && clear < 0.35 {
                break;
            }
            if digits >= 2 && value.to_string().bytes().all(|digit| digit == b'1') {
                continue;
            }
            let clear = (clear + if way.0 > 0.17 { 0.02 } else { 0.0 }).clamp(0.0, 1.0);
            if best.as_ref().is_none_or(|other| clear > other.clear) {
                best = Some(Number {
                    at: middle,
                    size: text.high,
                    value: sure.then_some(value),
                    clear,
                    digits,
                    pieces: members.to_vec(),
                });
            }
        }
    }
    best
}

impl Number {
    /// Whether this looks like writing rather than like pieces of a broken line.
    pub fn is_writing(&self) -> bool {
        self.value.is_some() || (self.digits >= 2 && self.clear > 0.68)
    }

    /// Takes the ink of the number away.
    pub fn erase(&self, mask: &mut Mask, pieces: &[Piece]) {
        for piece in &self.pieces {
            for index in &pieces[*piece].pixels {
                mask.on[*index as usize] = 0;
            }
        }
    }
}
