//! Cuts lines and arcs of a drawing where they meet, and finds the areas between them.

use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, TAU};

pub type Place = [f64; 2];

/// Places closer than this are one place, in the unit of the drawing.
pub const NEAR: f64 = 1e-6;
/// How far from a line the area beside it is looked at.
const BESIDE: f64 = 1e-5;
/// Curves that a drawing may have.
pub const MOST_CURVES: usize = 6_000;

/// A straight line or an arc from one place to another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Curve {
    Line {
        from: Place,
        to: Place,
    },
    /// Goes against the clock when `left` is set.
    Arc {
        from: Place,
        to: Place,
        center: Place,
        left: bool,
    },
}

fn minus(a: Place, b: Place) -> Place {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: Place, b: Place) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn dot(a: Place, b: Place) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

pub fn distance(a: Place, b: Place) -> f64 {
    let [x, y] = minus(a, b);
    x.hypot(y)
}

fn angle(center: Place, place: Place) -> f64 {
    let [x, y] = minus(place, center);
    y.atan2(x)
}

/// The turn from one angle to another against the clock, more than 0 and at most a full circle.
fn turn(from: f64, to: f64) -> f64 {
    let turn = (to - from).rem_euclid(TAU);
    if turn < 1e-12 {
        TAU
    } else {
        turn
    }
}

impl Curve {
    pub fn ends(&self) -> (Place, Place) {
        match *self {
            Self::Line { from, to } | Self::Arc { from, to, .. } => (from, to),
        }
    }

    /// The angle that an arc covers; below 0 when it goes with the clock.
    pub fn sweep(&self) -> f64 {
        match *self {
            Self::Line { .. } => 0.0,
            Self::Arc {
                from,
                to,
                center,
                left,
            } => {
                let (a, b) = (angle(center, from), angle(center, to));
                if left {
                    turn(a, b)
                } else {
                    -turn(b, a)
                }
            }
        }
    }

    pub fn length(&self) -> f64 {
        match *self {
            Self::Line { from, to } => distance(from, to),
            Self::Arc { from, center, .. } => self.sweep().abs() * distance(from, center),
        }
    }

    pub fn back(&self) -> Self {
        match *self {
            Self::Line { from, to } => Self::Line { from: to, to: from },
            Self::Arc {
                from,
                to,
                center,
                left,
            } => Self::Arc {
                from: to,
                to: from,
                center,
                left: !left,
            },
        }
    }

    pub fn middle(&self) -> Place {
        match *self {
            Self::Line { from, to } => [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0],
            Self::Arc { from, center, .. } => {
                let half = angle(center, from) + self.sweep() / 2.0;
                let radius = distance(from, center);
                [
                    center[0] + radius * half.cos(),
                    center[1] + radius * half.sin(),
                ]
            }
        }
    }

    /// The way of the curve at its middle.
    fn heading(&self) -> Place {
        match *self {
            Self::Line { from, to } => {
                let length = distance(from, to);
                [(to[0] - from[0]) / length, (to[1] - from[1]) / length]
            }
            Self::Arc {
                from, center, left, ..
            } => {
                let half = angle(center, from) + self.sweep() / 2.0;
                let side = if left { 1.0 } else { -1.0 };
                [-half.sin() * side, half.cos() * side]
            }
        }
    }

    /// Direction at the start, and how much the curve bends to the left there.
    fn start(&self) -> (f64, f64) {
        match *self {
            Self::Line { from, to } => (angle(from, to), 0.0),
            Self::Arc {
                from, center, left, ..
            } => {
                let side = if left { 1.0 } else { -1.0 };
                let bend = side / distance(from, center);
                (angle(center, from) + side * PI / 2.0, bend)
            }
        }
    }

    /// Share of the area that the curve goes around, against the clock.
    pub fn area(&self) -> f64 {
        let (from, to) = self.ends();
        let straight = cross(from, to) / 2.0;
        match *self {
            Self::Line { .. } => straight,
            Self::Arc { center, .. } => {
                let radius = distance(from, center);
                let sweep = self.sweep();
                straight + radius * radius * (sweep - sweep.sin()) / 2.0
            }
        }
    }

    /// Share of the volume that appears when the area turns around the vertical axis.
    pub fn turned_volume(&self) -> f64 {
        let (from, to) = self.ends();
        match *self {
            Self::Line { .. } => {
                let squares = from[0] * from[0] + from[0] * to[0] + to[0] * to[0];
                PI * squares * (to[1] - from[1]) / 3.0
            }
            Self::Arc { center, .. } => {
                let radius = distance(from, center);
                let start = angle(center, from);
                let end = start + self.sweep();
                let whole = |at: f64| {
                    let (sin, cos) = at.sin_cos();
                    let flat = center[0] * center[0] * radius * sin;
                    let mixed = center[0] * radius * radius * (at + sin * cos);
                    let round = radius.powi(3) * (sin - sin.powi(3) / 3.0);
                    flat + mixed + round
                };
                PI * (whole(end) - whole(start))
            }
        }
    }

    fn bounds(&self) -> [f64; 4] {
        let (from, to) = self.ends();
        match *self {
            Self::Line { .. } => [
                from[0].min(to[0]),
                from[1].min(to[1]),
                from[0].max(to[0]),
                from[1].max(to[1]),
            ],
            Self::Arc { center, .. } => {
                let radius = distance(from, center);
                [
                    center[0] - radius,
                    center[1] - radius,
                    center[0] + radius,
                    center[1] + radius,
                ]
            }
        }
    }

    /// Where a place lies on the curve, from 0 at its start to 1 at its end, when it lies on it.
    fn along(&self, place: Place) -> Option<f64> {
        let (from, to) = self.ends();
        if distance(place, from) <= NEAR {
            return Some(0.0);
        }
        if distance(place, to) <= NEAR {
            return Some(1.0);
        }
        match *self {
            Self::Line { .. } => {
                let way = minus(to, from);
                let length = distance(from, to);
                let own = minus(place, from);
                let part = dot(own, way) / (length * length);
                let away = cross(way, own).abs() / length;
                (away <= NEAR && part > 0.0 && part < 1.0).then_some(part)
            }
            Self::Arc { center, left, .. } => {
                let radius = distance(from, center);
                if (distance(place, center) - radius).abs() > NEAR {
                    return None;
                }
                let (start, own) = (angle(center, from), angle(center, place));
                let part = if left {
                    turn(start, own)
                } else {
                    turn(own, start)
                } / self.sweep().abs();
                (part < 1.0).then_some(part)
            }
        }
    }
}

/// The angle that a curve covers as seen from a place, against the clock.
fn seen(curve: &Curve, place: Place, depth: usize) -> f64 {
    let (from, to) = curve.ends();
    let (a, b) = (minus(from, place), minus(to, place));
    let straight = cross(a, b).atan2(dot(a, b));
    let Curve::Arc { center, left, .. } = *curve else {
        return straight;
    };
    if distance(place, center) >= distance(from, center) {
        return straight;
    }
    let side = cross(minus(to, from), minus(place, from));
    if side.abs() < 1e-7 * distance(from, center) && depth < 8 {
        let middle = curve.middle();
        let half = |from: Place, to: Place| {
            let half = Curve::Arc {
                from,
                to,
                center,
                left,
            };
            seen(&half, place, depth + 1)
        };
        return half(from, middle) + half(middle, to);
    }
    match (left, side < 0.0) {
        (true, true) => straight + TAU,
        (false, false) => straight - TAU,
        _ => straight,
    }
}

/// How often a closed line goes around a place, against the clock.
pub fn winding(outline: &[Curve], place: Place) -> i32 {
    let sum: f64 = outline.iter().map(|curve| seen(curve, place, 0)).sum();
    (sum / TAU).round() as i32
}

/// The endless line or the circle on which a curve lies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Track {
    Line { place: Place, way: Place },
    Circle { center: Place, radius: f64 },
}

impl Track {
    fn of(curve: &Curve) -> Self {
        match *curve {
            Curve::Line { from, .. } => Self::Line {
                place: from,
                way: curve.heading(),
            },
            Curve::Arc { from, center, .. } => Self::Circle {
                center,
                radius: distance(from, center),
            },
        }
    }

    /// Whether the curve lies on the track over its whole length.
    fn holds(&self, curve: &Curve) -> bool {
        let (from, to) = curve.ends();
        match (*self, *curve) {
            (Self::Line { place, way }, Curve::Line { .. }) => {
                let away = |other: Place| cross(way, minus(other, place)).abs() <= NEAR;
                away(from) && away(to)
            }
            (Self::Circle { center, radius }, Curve::Arc { center: own, .. }) => {
                distance(center, own) <= NEAR && (distance(from, own) - radius).abs() <= NEAR
            }
            _ => false,
        }
    }

    fn meet(&self, other: &Self) -> Vec<Place> {
        match (*self, *other) {
            (
                Self::Line { place, way },
                Self::Line {
                    place: other,
                    way: across,
                },
            ) => {
                let bend = cross(way, across);
                if bend.abs() < 1e-12 {
                    return Vec::new();
                }
                let part = cross(minus(other, place), across) / bend;
                vec![[place[0] + way[0] * part, place[1] + way[1] * part]]
            }
            (Self::Line { place, way }, Self::Circle { center, radius })
            | (Self::Circle { center, radius }, Self::Line { place, way }) => {
                let part = dot(minus(center, place), way);
                let foot = [place[0] + way[0] * part, place[1] + way[1] * part];
                let away = distance(foot, center);
                if away > radius + NEAR {
                    return Vec::new();
                }
                if (away - radius).abs() <= NEAR {
                    return vec![foot];
                }
                let half = (radius * radius - away * away).max(0.0).sqrt();
                let at = |half: f64| [foot[0] + way[0] * half, foot[1] + way[1] * half];
                vec![at(half), at(-half)]
            }
            (
                Self::Circle { center, radius },
                Self::Circle {
                    center: other,
                    radius: second,
                },
            ) => {
                let apart = distance(center, other);
                if apart < NEAR || apart > radius + second + NEAR {
                    return Vec::new();
                }
                if apart < (radius - second).abs() - NEAR {
                    return Vec::new();
                }
                let way = [
                    (other[0] - center[0]) / apart,
                    (other[1] - center[1]) / apart,
                ];
                let part = (apart * apart + radius * radius - second * second) / (2.0 * apart);
                let half = (radius * radius - part * part).max(0.0).sqrt();
                let foot = [center[0] + way[0] * part, center[1] + way[1] * part];
                let touching = (apart - radius - second).abs() <= NEAR
                    || (apart - (radius - second).abs()).abs() <= NEAR;
                if touching {
                    return vec![foot];
                }
                let at = |half: f64| [foot[0] - way[1] * half, foot[1] + way[0] * half];
                vec![at(half), at(-half)]
            }
        }
    }
}

/// A piece of a line between two places where something meets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub track: usize,
    pub curve: Curve,
}

/// The cut drawing. Each edge has two sides: `2 * edge` runs along it, `2 * edge + 1` against it.
#[derive(Debug, Clone, Default)]
pub struct Plane {
    pub places: Vec<Place>,
    /// Places that stay although the line goes straight on: every circle keeps two of them.
    pub kept: Vec<bool>,
    pub edges: Vec<Edge>,
    pub tracks: Vec<Track>,
    /// For each track the curve that brought it.
    pub origins: Vec<usize>,
    /// Sides that start at a place, against the clock.
    pub around: Vec<Vec<usize>>,
    /// The closed line to which each side belongs. The area lies to its left.
    pub loops: Vec<usize>,
    /// Area inside each closed line; below 0 when the area lies outside.
    pub areas: Vec<f64>,
    /// A place inside the area of each closed line.
    pub samples: Vec<Place>,
}

#[derive(Default)]
struct Places {
    all: Vec<Place>,
    cells: HashMap<(i64, i64), Vec<usize>>,
}

impl Places {
    fn cell(place: Place) -> (i64, i64) {
        let cell = |value: f64| (value / (4.0 * NEAR)).floor() as i64;
        (cell(place[0]), cell(place[1]))
    }

    fn add(&mut self, place: Place) -> usize {
        let (x, y) = Self::cell(place);
        for near in (-1..=1).flat_map(|a| (-1..=1).map(move |b| (x + a, y + b))) {
            let own = self.cells.get(&near).into_iter().flatten();
            for index in own {
                if distance(self.all[*index], place) <= 2.0 * NEAR {
                    return *index;
                }
            }
        }
        self.all.push(place);
        self.cells
            .entry((x, y))
            .or_default()
            .push(self.all.len() - 1);
        self.all.len() - 1
    }
}

impl Plane {
    pub fn side(&self, side: usize) -> Curve {
        let curve = self.edges[side / 2].curve;
        if side.is_multiple_of(2) {
            curve
        } else {
            curve.back()
        }
    }

    pub fn origin(&self, side: usize) -> usize {
        let edge = &self.edges[side / 2];
        if side.is_multiple_of(2) {
            edge.from
        } else {
            edge.to
        }
    }

    pub fn target(&self, side: usize) -> usize {
        self.origin(side ^ 1)
    }

    /// The next side around the area to the left.
    fn next(&self, side: usize) -> Option<usize> {
        let around = &self.around[self.target(side)];
        let own = around.iter().position(|other| *other == side ^ 1)?;
        Some(around[(own + around.len() - 1) % around.len()])
    }

    /// Cuts the curves where they meet.
    pub fn cut(curves: &[Curve]) -> Result<Self, String> {
        if curves.len() > MOST_CURVES {
            return Err(format!("a drawing may have at most {MOST_CURVES} lines"));
        }
        let mut places = Places::default();
        let mut plane = Self::default();
        let mut own_tracks = Vec::with_capacity(curves.len());
        let mut kept = HashSet::new();
        for (index, curve) in curves.iter().enumerate() {
            let (from, to) = curve.ends();
            let (a, b) = (places.add(from), places.add(to));
            if matches!(curve, Curve::Arc { .. }) {
                kept.extend([a, b]);
            }
            let known = plane.tracks.iter().position(|track| track.holds(curve));
            own_tracks.push(known.unwrap_or_else(|| {
                plane.tracks.push(Track::of(curve));
                plane.origins.push(index);
                plane.tracks.len() - 1
            }));
        }
        let bounds: Vec<[f64; 4]> = curves.iter().map(Curve::bounds).collect();
        let mut cuts: Vec<Vec<(f64, usize)>> = vec![Vec::new(); curves.len()];
        let mut order: Vec<usize> = (0..curves.len()).collect();
        order.sort_by(|a, b| bounds[*a][0].total_cmp(&bounds[*b][0]));
        for (rank, first) in order.iter().enumerate() {
            for second in &order[rank + 1..] {
                let (a, b) = (bounds[*first], bounds[*second]);
                if b[0] > a[2] + NEAR {
                    break;
                }
                if b[1] > a[3] + NEAR || a[1] > b[3] + NEAR {
                    continue;
                }
                let (one, two) = (&curves[*first], &curves[*second]);
                let (ends, others) = (one.ends(), two.ends());
                let mut found = vec![ends.0, ends.1, others.0, others.1];
                let (track, other) = (own_tracks[*first], own_tracks[*second]);
                if track != other {
                    found.extend(plane.tracks[track].meet(&plane.tracks[other]));
                }
                for place in found {
                    if let (Some(a), Some(b)) = (one.along(place), two.along(place)) {
                        let place = places.add(place);
                        cuts[*first].push((a, place));
                        cuts[*second].push((b, place));
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        for ((curve, mut cuts), track) in curves.iter().zip(cuts).zip(own_tracks) {
            let (from, to) = curve.ends();
            cuts.push((0.0, places.add(from)));
            cuts.push((1.0, places.add(to)));
            cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
            cuts.dedup_by_key(|cut| cut.1);
            for pair in cuts.windows(2) {
                let (mut from, mut to) = (pair[0].1, pair[1].1);
                let (mut start, mut end) = (places.all[from], places.all[to]);
                let piece = match *curve {
                    Curve::Line { .. } => {
                        if from > to {
                            (from, to, start, end) = (to, from, end, start);
                        }
                        Curve::Line {
                            from: start,
                            to: end,
                        }
                    }
                    Curve::Arc { center, left, .. } => {
                        if !left {
                            (from, to, start, end) = (to, from, end, start);
                        }
                        Curve::Arc {
                            from: start,
                            to: end,
                            center,
                            left: true,
                        }
                    }
                };
                if seen.insert((from, to, track)) {
                    plane.edges.push(Edge {
                        from,
                        to,
                        track,
                        curve: piece,
                    });
                }
            }
        }
        plane.kept = (0..places.all.len())
            .map(|place| kept.contains(&place))
            .collect();
        plane.places = places.all;
        plane.connect();
        Ok(plane)
    }

    /// The sides of each closed line in their order.
    pub fn rings(&self) -> Vec<Vec<usize>> {
        let mut seen = vec![false; self.loops.len()];
        let mut rings = Vec::new();
        for first in 0..seen.len() {
            let mut ring = Vec::new();
            let mut side = first;
            while !seen[side] {
                seen[side] = true;
                ring.push(side);
                side = self.next(side).unwrap_or(first);
            }
            if !ring.is_empty() {
                rings.push(ring);
            }
        }
        rings
    }

    /// For each closed line the one around the outside of the same area. A line that runs around
    /// everything has none.
    pub fn areas_of(&self) -> Vec<Option<usize>> {
        let mut outlines: Vec<Vec<Curve>> = vec![Vec::new(); self.areas.len()];
        for (side, name) in self.loops.iter().enumerate() {
            outlines[*name].push(self.side(side));
        }
        let outer: Vec<usize> = (0..self.areas.len())
            .filter(|name| self.areas[*name] > 0.0)
            .collect();
        let own = |name: usize| {
            if self.areas[name] > 0.0 {
                return Some(name);
            }
            let around = outer.iter().copied().filter(|other| {
                self.areas[*other] > -self.areas[name] - NEAR
                    && winding(&outlines[*other], self.samples[name]) != 0
            });
            around.min_by(|a, b| self.areas[*a].total_cmp(&self.areas[*b]))
        };
        (0..self.areas.len()).map(own).collect()
    }

    fn connect(&mut self) {
        let mut around: Vec<Vec<(f64, f64, usize)>> = vec![Vec::new(); self.places.len()];
        for side in 0..self.edges.len() * 2 {
            let (way, bend) = self.side(side).start();
            around[self.origin(side)].push((way.rem_euclid(TAU), bend, side));
        }
        self.around = around.into_iter().map(sorted).collect();
        let none = usize::MAX;
        self.loops = vec![none; self.edges.len() * 2];
        for first in 0..self.loops.len() {
            if self.loops[first] != none {
                continue;
            }
            let name = self.areas.len();
            let (mut area, mut longest, mut side) = (0.0, (0.0, first), first);
            while self.loops[side] == none {
                self.loops[side] = name;
                let curve = self.side(side);
                area += curve.area();
                if curve.length() > longest.0 {
                    longest = (curve.length(), side);
                }
                let Some(next) = self.next(side) else {
                    break;
                };
                side = next;
            }
            let curve = self.side(longest.1);
            let (middle, way) = (curve.middle(), curve.heading());
            self.areas.push(area);
            self.samples
                .push([middle[0] - way[1] * BESIDE, middle[1] + way[0] * BESIDE]);
        }
    }
}

/// Orders the sides at a place against the clock. Sides that start in the same direction are told
/// apart by how they bend.
fn sorted(mut sides: Vec<(f64, f64, usize)>) -> Vec<usize> {
    sides.sort_by(|a, b| a.0.total_cmp(&b.0));
    let count = sides.len();
    let gap = |index: usize| {
        let before = sides[(index + count - 1) % count].0;
        (sides[index].0 - before).rem_euclid(TAU)
    };
    let widest = (0..count).max_by(|a, b| gap(*a).total_cmp(&gap(*b)));
    sides.rotate_left(widest.unwrap_or(0));
    let mut start = 0;
    while start < count {
        let mut end = start + 1;
        while end < count && (sides[end].0 - sides[end - 1].0).rem_euclid(TAU) < 1e-5 {
            end += 1;
        }
        sides[start..end].sort_by(|a, b| a.1.total_cmp(&b.1));
        start = end;
    }
    sides.into_iter().map(|(_, _, side)| side).collect()
}
