//! Turns thinned ink into lines. Contours never cross, so a place where lines touch is split into
//! lines that pass each other, and a gap is closed only when nothing lies in it.

use crate::ink::{Mask, AROUND};

type Pixel = (i32, i32);

/// A line before its pixels are simplified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub pixels: Vec<Pixel>,
    pub closed: bool,
    /// The line has an end inside the map.
    pub unfinished: bool,
    /// Places where a gap was closed.
    pub gaps: Vec<Pixel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Free,
    Knot(usize),
}

struct Arm {
    pixels: Vec<Pixel>,
    ends: [End; 2],
}

/// How lines are put together, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rules {
    pub stroke: f64,
    /// The widest gap that is closed.
    pub gap: f64,
}

struct Net {
    arms: Vec<Arm>,
    /// The end that follows on an end, for both ends of every arm.
    next: Vec<[Option<(usize, usize)>; 2]>,
}

fn distance(a: Pixel, b: Pixel) -> f64 {
    f64::from(a.0 - b.0).hypot(f64::from(a.1 - b.1))
}

fn neighbours(mask: &Mask, (x, y): Pixel) -> impl Iterator<Item = Pixel> + '_ {
    [0, 2, 4, 6, 1, 3, 5, 7].into_iter().filter_map(move |k| {
        let (dx, dy) = AROUND[k];
        mask.get(x + dx, y + dy).then_some((x + dx, y + dy))
    })
}

fn branches(mask: &Mask, (x, y): Pixel) -> usize {
    let near = AROUND.map(|(dx, dy)| mask.get(x + dx, y + dy));
    (0..8).filter(|k| !near[*k] && near[(k + 1) % 8]).count()
}

const NONE: u32 = u32::MAX;

/// Splits the thinned ink at the places where more than two lines meet.
fn arms(mask: &Mask) -> (Vec<Arm>, usize) {
    let mut knot = vec![NONE; mask.on.len()];
    let mut knots = 0;
    let ink: Vec<usize> = (0..mask.on.len()).filter(|k| mask.on[*k] != 0).collect();
    let meets: Vec<usize> = ink
        .iter()
        .copied()
        .filter(|index| branches(mask, mask.place(*index)) >= 3)
        .collect();
    for start in &meets {
        if knot[*start] != NONE {
            continue;
        }
        let mut open = vec![*start];
        knot[*start] = knots as u32;
        while let Some(index) = open.pop() {
            for near in neighbours(mask, mask.place(index)) {
                if let Some(next) = mask.at(near.0, near.1) {
                    if knot[next] == NONE && branches(mask, near) >= 3 {
                        knot[next] = knots as u32;
                        open.push(next);
                    }
                }
            }
        }
        knots += 1;
    }
    let mut used = vec![false; mask.on.len()];
    let mut found = Vec::new();
    let walk = |start: Pixel, from: End, used: &mut Vec<bool>| {
        let mut pixels = vec![start];
        let mut place = start;
        if let Some(index) = mask.at(place.0, place.1) {
            used[index] = true;
        }
        loop {
            let mut step = None;
            let mut meets = None;
            for near in neighbours(mask, place) {
                let Some(index) = mask.at(near.0, near.1) else {
                    continue;
                };
                if knot[index] != NONE {
                    let id = End::Knot(knot[index] as usize);
                    if pixels.len() > 1 || id != from {
                        meets = Some(id);
                    }
                } else if !used[index] && step.is_none() {
                    step = Some((near, index));
                }
            }
            if let Some(id) = meets {
                return (pixels, id);
            }
            let Some((near, index)) = step else {
                return (pixels, End::Free);
            };
            used[index] = true;
            pixels.push(near);
            place = near;
        }
    };
    for index in ink.iter().filter(|index| knot[**index] != NONE) {
        for near in neighbours(mask, mask.place(*index)).collect::<Vec<_>>() {
            let Some(next) = mask.at(near.0, near.1) else {
                continue;
            };
            if knot[next] == NONE && !used[next] {
                let from = End::Knot(knot[*index] as usize);
                let (pixels, to) = walk(near, from, &mut used);
                found.push(Arm {
                    pixels,
                    ends: [from, to],
                });
            }
        }
    }
    for ends_only in [true, false] {
        for index in &ink {
            if used[*index] || knot[*index] != NONE {
                continue;
            }
            let place = mask.place(*index);
            if ends_only && neighbours(mask, place).count() > 1 {
                continue;
            }
            let (pixels, _) = walk(place, End::Free, &mut used);
            found.push(Arm {
                pixels,
                ends: [End::Free, End::Free],
            });
        }
    }
    (found, knots)
}

/// The direction in which an arm leaves a place near its end.
fn heading(pixels: &[Pixel], end: usize, reach: usize) -> (f64, f64) {
    let last = pixels.len() - 1;
    let (tip, back) = if end == 0 {
        (pixels[0], pixels[reach.min(last)])
    } else {
        (pixels[last], pixels[last - reach.min(last)])
    };
    let far = distance(tip, back);
    if far == 0.0 {
        return (0.0, 0.0);
    }
    (
        f64::from(tip.0 - back.0) / far,
        f64::from(tip.1 - back.1) / far,
    )
}

fn tip(pixels: &[Pixel], end: usize) -> Pixel {
    if end == 0 {
        pixels[0]
    } else {
        pixels[pixels.len() - 1]
    }
}

/// Finds which arms of a knot belong together, so that no two pairs cross.
///
/// The arms are in the order of the clock. A pair leaves an even number of arms on both sides, or
/// some of them stay alone.
fn pairs(cost: &[Vec<f64>], from: usize, to: usize) -> (f64, Vec<(usize, usize)>) {
    const ALONE: f64 = 0.9;
    if from >= to {
        return (0.0, Vec::new());
    }
    let (mut best, mut chosen) = pairs(cost, from + 1, to);
    best += ALONE;
    for other in from + 1..to {
        let (inside, mut first) = pairs(cost, from + 1, other);
        let (outside, second) = pairs(cost, other + 1, to);
        let sum = inside + outside + cost[from][other];
        if sum < best {
            best = sum;
            first.push((from, other));
            first.extend(second);
            chosen = first;
        }
    }
    (best, chosen)
}

impl Net {
    /// Removes the hairs that thinning leaves, and joins knots that are close to each other.
    fn from(mask: &Mask, rules: Rules) -> (Self, Vec<Vec<(usize, usize)>>) {
        let (mut arms, knots) = arms(mask);
        let short = rules.stroke * 1.2 + 1.0;
        arms.retain(|arm| {
            let hair = matches!(
                arm.ends,
                [End::Free, End::Knot(_)] | [End::Knot(_), End::Free]
            );
            !hair || arm.pixels.len() as f64 > short
        });
        let mut root: Vec<usize> = (0..knots).collect();
        fn top(root: &mut [usize], mut at: usize) -> usize {
            while root[at] != at {
                root[at] = root[root[at]];
                at = root[at];
            }
            at
        }
        arms.retain(|arm| {
            let [End::Knot(a), End::Knot(b)] = arm.ends else {
                return true;
            };
            if arm.pixels.len() as f64 > rules.stroke * 3.0 + 2.0 {
                return true;
            }
            let (a, b) = (top(&mut root, a), top(&mut root, b));
            root[a] = b;
            false
        });
        let mut meeting = vec![Vec::new(); knots];
        for (index, arm) in arms.iter().enumerate() {
            for (end, there) in arm.ends.iter().enumerate() {
                if let End::Knot(id) = there {
                    meeting[top(&mut root, *id)].push((index, end));
                }
            }
        }
        let next = vec![[None; 2]; arms.len()];
        (Self { arms, next }, meeting)
    }

    fn join(&mut self, a: (usize, usize), b: (usize, usize)) {
        self.next[a.0][a.1] = Some(b);
        self.next[b.0][b.1] = Some(a);
    }

    /// Leads the lines through the places where they meet.
    fn untie(&mut self, meeting: &[Vec<(usize, usize)>], rules: Rules) {
        let reach = (rules.stroke * 2.5) as usize + 3;
        for ends in meeting.iter().filter(|ends| ends.len() > 1) {
            let count = ends.len() as f64;
            let tips: Vec<Pixel> = ends
                .iter()
                .map(|(arm, end)| tip(&self.arms[*arm].pixels, *end))
                .collect();
            let middle = (
                tips.iter().map(|p| f64::from(p.0)).sum::<f64>() / count,
                tips.iter().map(|p| f64::from(p.1)).sum::<f64>() / count,
            );
            let mut order: Vec<(f64, usize, usize, (f64, f64))> = ends
                .iter()
                .map(|(arm, end)| {
                    let pixels = &self.arms[*arm].pixels;
                    let last = pixels.len() - 1;
                    let far = if *end == 0 {
                        pixels[reach.min(last)]
                    } else {
                        pixels[last - reach.min(last)]
                    };
                    let angle = (f64::from(far.1) - middle.1).atan2(f64::from(far.0) - middle.0);
                    (angle, *arm, *end, heading(pixels, *end, reach))
                })
                .collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0));
            order.truncate(12);
            let cost: Vec<Vec<f64>> = order
                .iter()
                .map(|a| {
                    order
                        .iter()
                        .map(|b| {
                            let same = a.3 .0 * b.3 .0 + a.3 .1 * b.3 .1;
                            (same + 1.0) / 2.0
                        })
                        .collect()
                })
                .collect();
            let chosen = pairs(&cost, 0, order.len()).1;
            let several = chosen.len() > 1;
            for (a, b) in chosen {
                let (a, b) = ((order[a].1, order[a].2), (order[b].1, order[b].2));
                if a.0 == b.0 && self.arms[a.0].pixels.len() < 6 {
                    continue;
                }
                self.join(a, b);
                if several {
                    for (arm, end) in [a, b] {
                        self.shorten(arm, end, rules.stroke as usize);
                    }
                }
            }
        }
    }

    fn shorten(&mut self, arm: usize, end: usize, by: usize) {
        let pixels = &mut self.arms[arm].pixels;
        let by = by.min(pixels.len() / 3);
        if end == 0 {
            pixels.drain(..by);
        } else {
            pixels.truncate(pixels.len() - by);
        }
    }

    /// Closes gaps, the surest first. A line of ink or an earlier link in the way forbids it.
    fn bridge(&mut self, taken: &mut Mask, rules: Rules) -> Vec<(Pixel, Pixel)> {
        let reach = (rules.stroke * 4.0) as usize + 6;
        let margin = rules.stroke * 2.0 + 2.0;
        let inside = |(x, y): Pixel| {
            f64::from(x) > margin
                && f64::from(y) > margin
                && f64::from(x) < taken.width as f64 - margin
                && f64::from(y) < taken.height as f64 - margin
        };
        let ends: Vec<(usize, usize, Pixel, (f64, f64))> = (0..self.arms.len())
            .flat_map(|arm| [(arm, 0), (arm, 1)])
            .filter(|(arm, end)| self.next[*arm][*end].is_none())
            .map(|(arm, end)| {
                let pixels = &self.arms[arm].pixels;
                (arm, end, tip(pixels, end), heading(pixels, end, reach))
            })
            .filter(|(_, _, place, _)| inside(*place))
            .collect();
        let room = rules.gap.max(1.0);
        let cell = |(x, y): Pixel| {
            (
                (f64::from(x) / room).floor() as i32,
                (f64::from(y) / room).floor() as i32,
            )
        };
        let mut near = std::collections::HashMap::<(i32, i32), Vec<usize>>::new();
        for (index, end) in ends.iter().enumerate() {
            near.entry(cell(end.2)).or_default().push(index);
        }
        let mut options = Vec::new();
        for (index, a) in ends.iter().enumerate() {
            let (cx, cy) = cell(a.2);
            for (dx, dy) in AROUND.into_iter().chain([(0, 0)]) {
                for other in near.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    if *other <= index {
                        continue;
                    }
                    let b = &ends[*other];
                    let far = distance(a.2, b.2);
                    let same = a.0 == b.0;
                    if far > room || (same && (self.arms[a.0].pixels.len() as f64) < far * 3.0) {
                        continue;
                    }
                    let way = (
                        f64::from(b.2 .0 - a.2 .0) / far.max(1.0),
                        f64::from(b.2 .1 - a.2 .1) / far.max(1.0),
                    );
                    let ahead = a.3 .0 * way.0 + a.3 .1 * way.1;
                    let behind = -(b.3 .0 * way.0 + b.3 .1 * way.1);
                    if far > rules.stroke * 2.0 + 2.0 && (ahead < 0.4 || behind < 0.4) {
                        continue;
                    }
                    let bend = 2.0 - ahead - behind;
                    options.push((far * (1.0 + 3.0 * bend) + 4.0 * bend, index, *other));
                }
            }
        }
        options.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut closed = Vec::new();
        for (_, a, b) in options {
            let (a, b) = (&ends[a], &ends[b]);
            if self.next[a.0][a.1].is_some() || self.next[b.0][b.1].is_some() {
                continue;
            }
            let way = straight(a.2, b.2);
            let free = way.iter().all(|place| {
                distance(*place, a.2) < 2.5
                    || distance(*place, b.2) < 2.5
                    || !(taken.get(place.0, place.1)
                        || taken.get(place.0 + 1, place.1)
                        || taken.get(place.0, place.1 + 1))
            });
            if !free {
                continue;
            }
            for place in way {
                if let Some(index) = taken.at(place.0, place.1) {
                    taken.on[index] = 1;
                }
            }
            closed.push((a.2, b.2));
            self.join((a.0, a.1), (b.0, b.1));
        }
        closed
    }

    /// Follows the links from arm to arm.
    fn paths(&self) -> Vec<Path> {
        let mut used = vec![false; self.arms.len()];
        let mut found = Vec::new();
        for ends_only in [true, false] {
            for start in 0..self.arms.len() {
                let Some(end) = (0..2)
                    .find(|end| self.next[start][*end].is_none())
                    .or((!ends_only).then_some(0))
                else {
                    continue;
                };
                if used[start] {
                    continue;
                }
                let mut pixels: Vec<Pixel> = Vec::new();
                let (mut arm, mut enter) = (start, end);
                let closed = loop {
                    used[arm] = true;
                    let part = &self.arms[arm].pixels;
                    if enter == 0 {
                        pixels.extend(part);
                    } else {
                        pixels.extend(part.iter().rev());
                    }
                    match self.next[arm][1 - enter] {
                        None => break false,
                        Some((next, _)) if used[next] => break true,
                        Some((next, end)) => (arm, enter) = (next, end),
                    }
                };
                found.push(Path {
                    pixels,
                    closed,
                    unfinished: false,
                    gaps: Vec::new(),
                });
            }
        }
        found
    }
}

/// The pixels on a straight line.
fn straight(a: Pixel, b: Pixel) -> Vec<Pixel> {
    let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
    (0..=steps)
        .map(|k| {
            let at = |from: i32, to: i32| {
                (f64::from(from) + f64::from(to - from) * f64::from(k) / f64::from(steps)).round()
                    as i32
            };
            (at(a.0, b.0), at(a.1, b.1))
        })
        .collect()
}

/// Finds the lines in thinned ink.
pub fn lines(mask: &Mask, rules: Rules) -> Vec<Path> {
    let (mut net, meeting) = Net::from(mask, rules);
    net.untie(&meeting, rules);
    let mut taken = mask.clone();
    let mut gaps = Vec::new();
    for share in [0.35, 1.0] {
        let rules = Rules {
            gap: rules.gap * share,
            ..rules
        };
        gaps.extend(net.bridge(&mut taken, rules));
    }
    let mut found = net.paths();
    let edge = rules.stroke * 2.0 + 2.0;
    let (wide, high) = (mask.width as i32, mask.height as i32);
    let mut owner = std::collections::HashMap::new();
    for (index, path) in found.iter_mut().enumerate() {
        if !path.closed {
            let far = distance(tip(&path.pixels, 0), tip(&path.pixels, 1));
            if far < 2.5 && path.pixels.len() > 8 {
                path.closed = true;
            }
        }
        if !path.closed {
            for end in 0..2 {
                let (x, y) = tip(&path.pixels, end);
                let ways = [
                    (f64::from(x), (0, y)),
                    (f64::from(y), (x, 0)),
                    (f64::from(wide - 1 - x), (wide - 1, y)),
                    (f64::from(high - 1 - y), (x, high - 1)),
                ];
                let near = ways.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
                match near {
                    Some((far, out)) if far <= edge => {
                        if out != (x, y) {
                            let at = if end == 0 { 0 } else { path.pixels.len() };
                            path.pixels.insert(at, out);
                        }
                    }
                    _ => path.unfinished = true,
                }
            }
        }
        for place in &path.pixels {
            owner.insert(*place, index);
        }
    }
    for (a, b) in gaps.into_iter().filter(|(a, b)| distance(*a, *b) > 2.5) {
        if let Some(index) = owner.get(&a).or(owner.get(&b)) {
            found[*index].gaps.push(((a.0 + b.0) / 2, (a.1 + b.1) / 2));
        }
    }
    found
}
