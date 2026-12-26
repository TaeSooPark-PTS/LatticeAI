//! Makes sure that no contour crosses or touches another one, or itself.
//!
//! Places are whole numbers of 1/64 pixel, so every test for a crossing is exact.

use std::collections::{HashMap, HashSet};

/// Parts of a pixel.
pub const PARTS: i64 = 64;

pub type Place = (i64, i64);

/// A contour with places in 1/64 pixel. A closed one does not repeat its first place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub places: Vec<Place>,
    pub closed: bool,
    pub unfinished: bool,
    pub gaps: Vec<Place>,
}

impl Line {
    pub fn segments(&self) -> usize {
        match self.places.len() {
            0 | 1 => 0,
            count if self.closed => count,
            count => count - 1,
        }
    }

    pub fn segment(&self, index: usize) -> (Place, Place) {
        (
            self.places[index],
            self.places[(index + 1) % self.places.len()],
        )
    }

    pub fn length(&self) -> f64 {
        (0..self.segments())
            .map(|k| {
                let (a, b) = self.segment(k);
                far(a, b)
            })
            .sum()
    }
}

/// What was done to get rid of crossings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tidied {
    /// Crossings and touches in the traced lines.
    pub found: usize,
    /// Lines left out because their crossing could not be solved.
    pub dropped: usize,
}

fn far(a: Place, b: Place) -> f64 {
    ((a.0 - b.0) as f64).hypot((a.1 - b.1) as f64)
}

fn side(a: Place, b: Place, c: Place) -> i64 {
    ((b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)).signum()
}

fn between(a: Place, b: Place, c: Place) -> bool {
    (a.0.min(b.0)..=a.0.max(b.0)).contains(&c.0) && (a.1.min(b.1)..=a.1.max(b.1)).contains(&c.1)
}

/// How two pieces of lines meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meeting {
    Apart,
    Touch,
    Cross,
}

/// Compares two straight pieces.
pub fn meeting((a, b): (Place, Place), (c, d): (Place, Place)) -> Meeting {
    let (one, two) = (side(a, b, c), side(a, b, d));
    let (three, four) = (side(c, d, a), side(c, d, b));
    if one * two < 0 && three * four < 0 {
        return Meeting::Cross;
    }
    let touches = (one == 0 && between(a, b, c))
        || (two == 0 && between(a, b, d))
        || (three == 0 && between(c, d, a))
        || (four == 0 && between(c, d, b));
    if touches {
        Meeting::Touch
    } else {
        Meeting::Apart
    }
}

/// Two pieces that meet: line and piece of the one, then of the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Clash {
    pub a: (usize, usize),
    pub b: (usize, usize),
    pub cross: bool,
}

const CELL: i64 = 12 * PARTS;

fn cells((a, b): (Place, Place)) -> Vec<(i64, i64)> {
    let low = (a.0.min(b.0).div_euclid(CELL), a.1.min(b.1).div_euclid(CELL));
    let high = (a.0.max(b.0).div_euclid(CELL), a.1.max(b.1).div_euclid(CELL));
    if low == high {
        return vec![low];
    }
    let mut found = Vec::new();
    for x in low.0..=high.0 {
        for y in low.1..=high.1 {
            let corners = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .map(|(dx, dy)| side(a, b, ((x + dx) * CELL, (y + dy) * CELL)));
            let one_side = corners.iter().all(|s| *s == corners[0]) && corners[0] != 0;
            if !one_side {
                found.push((x, y));
            }
        }
    }
    found
}

/// Finds every pair of pieces that cross or touch. Neighbours on one line may share their place.
pub fn clashes(lines: &[Line]) -> Vec<Clash> {
    let mut grid: HashMap<(i64, i64), Vec<(usize, usize)>> = HashMap::new();
    for (line, one) in lines.iter().enumerate() {
        for piece in 0..one.segments() {
            for cell in cells(one.segment(piece)) {
                grid.entry(cell).or_default().push((line, piece));
            }
        }
    }
    let mut found = HashSet::new();
    for held in grid.values() {
        for (index, a) in held.iter().enumerate() {
            for b in &held[index + 1..] {
                let (a, b) = if a <= b { (*a, *b) } else { (*b, *a) };
                if a == b {
                    continue;
                }
                let one = lines[a.0].segment(a.1);
                let two = lines[b.0].segment(b.1);
                let count = lines[a.0].segments();
                let next = a.0 == b.0
                    && (b.1 == a.1 + 1 || (lines[a.0].closed && a.1 == 0 && b.1 == count - 1));
                if next {
                    let (first, shared, last) = if b.1 == a.1 + 1 {
                        (one.0, one.1, two.1)
                    } else {
                        (two.0, two.1, one.1)
                    };
                    let back = side(first, shared, last) == 0
                        && (shared.0 - first.0) * (last.0 - shared.0)
                            + (shared.1 - first.1) * (last.1 - shared.1)
                            < 0;
                    if back || count == 2 {
                        found.insert(Clash { a, b, cross: false });
                    }
                    continue;
                }
                match meeting(one, two) {
                    Meeting::Apart => {}
                    kind => {
                        found.insert(Clash {
                            a,
                            b,
                            cross: kind == Meeting::Cross,
                        });
                    }
                }
            }
        }
    }
    let mut found: Vec<Clash> = found.into_iter().collect();
    found.sort_by_key(|clash| (clash.a, clash.b));
    found
}

/// Removes places that repeat, and pieces that run back on themselves.
fn clean(line: &mut Line) {
    loop {
        let before = line.places.len();
        line.places.dedup();
        while line.closed && line.places.len() > 1 && line.places.first() == line.places.last() {
            line.places.pop();
        }
        let count = line.places.len();
        if count >= 3 {
            let keep: Vec<bool> = (0..count)
                .map(|k| {
                    if !line.closed && (k == 0 || k == count - 1) {
                        return true;
                    }
                    let (a, b, c) = (
                        line.places[(k + count - 1) % count],
                        line.places[k],
                        line.places[(k + 1) % count],
                    );
                    let ahead = (b.0 - a.0) * (c.0 - b.0) + (b.1 - a.1) * (c.1 - b.1);
                    side(a, b, c) != 0 || ahead > 0
                })
                .collect();
            let mut keep = keep.into_iter();
            line.places.retain(|_| keep.next().unwrap_or(true));
        }
        if line.places.len() == before {
            return;
        }
    }
}

/// Connects the ends the other way round, so that the two pieces no longer cross.
fn swap(lines: &mut [Line], clash: Clash) {
    let ((la, i), (lb, j)) = (clash.a, clash.b);
    if la == lb {
        lines[la].places[i + 1..=j].reverse();
        return;
    }
    let closed = (lines[la].closed, lines[lb].closed);
    let mut a = std::mem::take(&mut lines[la]);
    let mut b = std::mem::take(&mut lines[lb]);
    let (mut a, mut b, i, j) = match closed {
        (true, false) => {
            std::mem::swap(&mut a, &mut b);
            (a, b, j, i)
        }
        _ => (a, b, i, j),
    };
    let (a0, a1) = a.segment(i);
    let (b0, b1) = b.segment(j);
    let straight = far(a0, b1) + far(b0, a1) <= far(a0, b0) + far(a1, b1);
    if b.closed {
        let count = b.places.len();
        let mut ring: Vec<Place> = (0..count).map(|k| b.places[(j + 1 + k) % count]).collect();
        if !straight {
            ring.reverse();
        }
        a.places.splice(i + 1..i + 1, ring);
        a.gaps.append(&mut b.gaps);
        lines[la] = a;
        return;
    }
    let mut end_a = a.places.split_off(i + 1);
    let mut end_b = b.places.split_off(j + 1);
    if straight {
        a.places.append(&mut end_b);
        b.places.append(&mut end_a);
    } else {
        let mut start_b = std::mem::take(&mut b.places);
        start_b.reverse();
        a.places.append(&mut start_b);
        end_a.reverse();
        end_a.append(&mut end_b);
        b.places = end_a;
    }
    let unfinished = a.unfinished || b.unfinished;
    (a.unfinished, b.unfinished) = (unfinished, unfinished);
    lines[la] = a;
    lines[lb] = b;
}

/// Moves the place where two lines touch a quarter of a pixel away.
fn part(lines: &mut [Line], clash: Clash) {
    let one = lines[clash.a.0].segment(clash.a.1);
    let two = lines[clash.b.0].segment(clash.b.1);
    let on = |(a, b): (Place, Place), c: Place| side(a, b, c) == 0 && between(a, b, c);
    let count_a = lines[clash.a.0].places.len();
    let count_b = lines[clash.b.0].places.len();
    let (line, at, against) = if on(two, one.0) {
        (clash.a.0, clash.a.1, two)
    } else if on(two, one.1) {
        (clash.a.0, (clash.a.1 + 1) % count_a, two)
    } else if on(one, two.0) {
        (clash.b.0, clash.b.1, one)
    } else {
        (clash.b.0, (clash.b.1 + 1) % count_b, one)
    };
    let moved = &mut lines[line];
    let count = moved.places.len();
    if !moved.closed && (at == 0 || at == count - 1) {
        moved.places.remove(at);
        return;
    }
    let place = moved.places[at];
    let near = [
        moved.places[(at + count - 1) % count],
        moved.places[(at + 1) % count],
    ];
    let (a, b) = against;
    let pull: i64 = near.iter().map(|n| side(a, b, *n)).sum();
    let long = far(a, b);
    if pull == 0 || long == 0.0 {
        moved.places.remove(at);
        return;
    }
    let step = PARTS as f64 / 4.0 * pull.signum() as f64 / long;
    moved.places[at] = (
        place.0 - ((b.1 - a.1) as f64 * step).round() as i64,
        place.1 + ((b.0 - a.0) as f64 * step).round() as i64,
    );
}

const ROUNDS: usize = 60;

/// Solves every crossing of the lines. A line that still crosses another one in the end is left out.
pub fn untangle(lines: &mut Vec<Line>) -> Tidied {
    for line in lines.iter_mut() {
        clean(line);
    }
    let mut report = Tidied::default();
    for round in 0..ROUNDS {
        let found = clashes(lines);
        if round == 0 {
            report.found = found.len();
        }
        if found.is_empty() {
            break;
        }
        let mut busy = HashSet::new();
        for clash in found {
            if busy.contains(&clash.a.0) || busy.contains(&clash.b.0) {
                continue;
            }
            busy.extend([clash.a.0, clash.b.0]);
            if clash.cross {
                swap(lines, clash);
            } else {
                part(lines, clash);
            }
            clean(&mut lines[clash.a.0]);
            clean(&mut lines[clash.b.0]);
        }
    }
    drop_empty(lines);
    loop {
        let found = clashes(lines);
        let Some(clash) = found.first() else {
            break;
        };
        let (a, b) = (clash.a.0, clash.b.0);
        let gone = if lines[a].length() < lines[b].length() {
            a
        } else {
            b
        };
        lines.remove(gone);
        report.dropped += 1;
    }
    report
}

fn drop_empty(lines: &mut Vec<Line>) {
    lines.retain(|line| line.places.len() >= if line.closed { 3 } else { 2 });
}

fn simple(places: &[Place], limit: f64) -> Vec<Place> {
    let last = places.len() - 1;
    let mut keep = vec![false; places.len()];
    keep[0] = true;
    keep[last] = true;
    let mut open = vec![(0, last)];
    while let Some((from, to)) = open.pop() {
        let (a, b) = (places[from], places[to]);
        let long = far(a, b);
        let mut worst = (limit, None);
        for (index, c) in places.iter().enumerate().take(to).skip(from + 1) {
            let off = if long == 0.0 {
                far(a, *c)
            } else {
                let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
                (area as f64).abs() / long
            };
            if off > worst.0 {
                worst = (off, Some(index));
            }
        }
        if let Some(index) = worst.1 {
            keep[index] = true;
            open.push((from, index));
            open.push((index, to));
        }
    }
    places
        .iter()
        .zip(keep)
        .filter_map(|(place, keep)| keep.then_some(*place))
        .collect()
}

fn smaller(line: &Line, limit: f64) -> Line {
    let mut places = line.places.clone();
    if line.closed {
        places.push(line.places[0]);
        let half = (0..places.len())
            .max_by(|a, b| far(places[0], places[*a]).total_cmp(&far(places[0], places[*b])))
            .unwrap_or(0);
        let mut first = simple(&places[..=half], limit);
        first.pop();
        first.extend(simple(&places[half..], limit));
        first.pop();
        places = first;
    } else {
        places = simple(&places, limit);
    }
    if places.len() < 3 && line.closed {
        return line.clone();
    }
    Line {
        places,
        ..line.clone()
    }
}

/// Rounds the steps of the pixels off. The ends of an open line stay where they are.
fn smooth(line: &Line) -> Line {
    let count = line.places.len();
    if count < 5 {
        return line.clone();
    }
    let at = |k: i64| {
        let index = if line.closed {
            k.rem_euclid(count as i64)
        } else {
            k.clamp(0, count as i64 - 1)
        };
        line.places[index as usize]
    };
    let places = (0..count as i64)
        .map(|k| {
            let room = if line.closed {
                2
            } else {
                k.min(count as i64 - 1 - k).min(2)
            };
            let parts: Vec<Place> = (-room..=room).map(|d| at(k + d)).collect();
            let number = parts.len() as i64;
            (
                parts.iter().map(|p| p.0).sum::<i64>().div_euclid(number),
                parts.iter().map(|p| p.1).sum::<i64>().div_euclid(number),
            )
        })
        .collect();
    Line {
        places,
        ..line.clone()
    }
}

/// Leaves out places that say little. Where that makes lines meet, the full line comes back.
pub fn simplify(lines: &mut [Line], limit: f64) {
    let steps: Vec<[Line; 3]> = lines
        .iter()
        .map(|line| {
            let round = smooth(line);
            [
                smaller(&round, limit),
                smaller(line, limit / 2.0),
                line.clone(),
            ]
        })
        .collect();
    let mut level = vec![0; lines.len()];
    let mut now: Vec<Line> = steps.iter().map(|step| step[0].clone()).collect();
    loop {
        let mut raised = false;
        for clash in clashes(&now) {
            for line in [clash.a.0, clash.b.0] {
                if level[line] < 2 {
                    level[line] += 1;
                    raised = true;
                }
            }
        }
        if !raised {
            break;
        }
        for (index, line) in now.iter_mut().enumerate() {
            line.clone_from(&steps[index][level[index]]);
        }
    }
    lines.clone_from_slice(&now);
}
