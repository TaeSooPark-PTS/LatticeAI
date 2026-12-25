//! Reads whole pages: which staves belong together, where the bars are, and what they hold.

use serde::{Deserialize, Serialize};

use crate::events::{self, Cell, Clef, Holding, Meter};
use crate::net::Net;
use crate::page::{Back, Page, Picture, SPACE};
use crate::signs::{self, Kind, Sign};
use crate::staves::{self, Staff};
use crate::time::{self, Timing};
use crate::Problem;

/// How a bar line looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Line {
    pub double: bool,
    pub heavy: bool,
    /// The music before the line is played again.
    pub back: bool,
    /// Playing again starts after the line.
    pub forward: bool,
}

/// A bar of all staves.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub cells: Vec<Cell>,
    pub timing: Timing,
    /// The state of each staff at the start of the bar.
    pub holding: Vec<Holding>,
    pub meter: Option<Meter>,
    pub before: Line,
    pub after: Line,
    /// Signs that were read in another way so that the times add up.
    pub changed: usize,
    /// First bar of a line of music.
    pub starts_line: bool,
    /// Where the bar stands in the picture: left, top, right, bottom.
    pub place: [f32; 4],
}

/// What was read from a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    pub bars: Vec<Bar>,
    /// Staves of the largest line of music.
    pub staves: usize,
    /// Whether bar lines run through between each staff and the next.
    pub joined: Vec<bool>,
    pub wide: usize,
    pub high: usize,
}

/// What lasts from one page to the next.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Carry {
    pub holding: Vec<Holding>,
    pub meter: Option<Meter>,
}

/// A line of music while it is read: signs with their places on the page.
struct System {
    staves: Vec<Staff>,
    /// Signs of each staff; `x` is a place on the page, `y` one of the straight staff.
    signs: Vec<Vec<Sign>>,
}

/// Reads one page.
pub fn read(net: &Net, picture: &Picture, carry: &mut Carry) -> Result<Sheet, Problem> {
    read_by(picture, carry, |page, staff| signs_of(net, page, staff))
}

/// Reads one page whose signs come from somewhere else. Their `x` is a place on the level page.
pub fn read_by(
    picture: &Picture,
    carry: &mut Carry,
    find: impl Fn(&Page, &Staff) -> Vec<Sign>,
) -> Result<Sheet, Problem> {
    let (page, back) = picture.level()?;
    let staves = staves::find(&page);
    if staves.is_empty() {
        return Err(Problem::NoMusic("there are no staves on the page".into()));
    }
    let systems: Vec<System> = staves::systems(&page, &staves)
        .into_iter()
        .map(|indexes| {
            let staves: Vec<Staff> = indexes.iter().map(|index| staves[*index].clone()).collect();
            let signs = staves.iter().map(|staff| {
                let mut signs = find(&page, staff);
                opening(&mut signs, staff);
                signs
            });
            System {
                signs: signs.collect(),
                staves,
            }
        })
        .collect();
    Ok(assemble(&page, &back, &systems, carry, picture))
}

fn signs_of(net: &Net, page: &Page, staff: &Staff) -> Vec<Sign> {
    let strip = staff.straight(page);
    let mut signs = signs::find(net, &strip, 0.08);
    for sign in &mut signs {
        sign.x = staff.start() + sign.x * staff.size;
    }
    signs
}

/// Every line of music begins with a clef, so the best hint of one counts there.
fn opening(signs: &mut [Sign], staff: &Staff) {
    let clef = |sign: &Sign| {
        let known = matches!(
            sign.kind,
            Kind::ClefG | Kind::ClefF | Kind::ClefC | Kind::ClefTenor
        );
        known && sign.x < staff.left + 6.0 * SPACE
    };
    if signs.iter().any(|sign| clef(sign) && counts(sign)) {
        return;
    }
    let hints = signs
        .iter_mut()
        .filter(|sign| clef(sign) && sign.kind != Kind::ClefTenor);
    if let Some(best) = hints.max_by(|a, b| a.sure.total_cmp(&b.sure)) {
        best.sure = 1.0;
    }
}

/// Limits below which a sign is only a hint.
fn counts(sign: &Sign) -> bool {
    let least = match sign.kind {
        Kind::Dot => 0.08,
        Kind::Bar | Kind::HeavyBar => 0.3,
        Kind::Grace => 0.45,
        _ => 0.38,
    };
    sign.sure >= least
}

/// A bar line over all staves, or the edge of the line of music.
#[derive(Debug, Clone, Copy)]
struct Edge {
    x: f32,
    end: f32,
    line: Line,
}

fn edges(system: &System) -> Vec<Edge> {
    let mut lines: Vec<(f32, bool, usize)> = Vec::new();
    for (staff, signs) in system.signs.iter().enumerate() {
        for sign in signs.iter().filter(|sign| counts(sign)) {
            if matches!(sign.kind, Kind::Bar | Kind::HeavyBar) {
                lines.push((sign.x, sign.kind == Kind::HeavyBar, staff));
            }
        }
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let count = system.staves.len();
    let mut groups: Vec<(f32, bool, Vec<usize>)> = Vec::new();
    for (x, heavy, staff) in lines {
        match groups.last_mut() {
            Some((middle, thick, staves)) if x - *middle < 3.6 => {
                let seen = staves.len() as f32;
                *middle = (*middle * seen + x) / (seen + 1.0);
                *thick |= heavy;
                staves.push(staff);
            }
            _ => groups.push((x, heavy, vec![staff])),
        }
    }
    groups.retain(|(_, _, staves)| {
        let mut own = staves.clone();
        own.sort_unstable();
        own.dedup();
        own.len() * 2 > count
    });
    let mut edges: Vec<Edge> = Vec::new();
    for (x, heavy, _) in groups {
        match edges.last_mut() {
            Some(edge) if x - edge.end < 11.0 => {
                edge.end = x;
                edge.line.double = true;
                edge.line.heavy |= heavy;
            }
            _ => edges.push(Edge {
                x,
                end: x,
                line: Line {
                    heavy,
                    ..Line::default()
                },
            }),
        }
    }
    for edge in &mut edges {
        let near = |from: f32, to: f32| {
            let dots = system.signs.iter().flatten().filter(|sign| {
                sign.kind == Kind::RepeatDot && sign.sure > 0.35 && (from..to).contains(&sign.x)
            });
            dots.count() * 2 > count
        };
        edge.line.back = near(edge.x - 12.0, edge.x - 1.0);
        edge.line.forward = near(edge.end + 1.0, edge.end + 12.0);
    }
    edges
}

fn assemble(
    page: &Page,
    back: &Back,
    systems: &[System],
    carry: &mut Carry,
    picture: &Picture,
) -> Sheet {
    let most = systems
        .iter()
        .map(|system| system.staves.len())
        .max()
        .unwrap_or(0);
    let start = Holding {
        clef: Clef::TREBLE,
        key: 0,
    };
    let unknown = carry.holding.is_empty();
    carry.holding.resize(most.max(carry.holding.len()), start);
    if let (true, [_, low]) = (unknown, carry.holding.as_mut_slice()) {
        low.clef = Clef::BASS;
    }
    let mut sheet = Sheet {
        bars: Vec::new(),
        staves: most,
        joined: joined(page, systems, most),
        wide: picture.wide,
        high: picture.high,
    };
    let mut unmeasured = Vec::new();
    for system in systems {
        let edges = edges(system);
        let first = &system.staves[0];
        let last = &system.staves[system.staves.len() - 1];
        let mut left = first.left - SPACE;
        let mut before = Line::default();
        let mut edges = edges.into_iter().peekable();
        if let Some(edge) = edges.next_if(|edge| edge.x < first.left + 2.0 * SPACE) {
            before = edge.line;
        }
        let end = Edge {
            x: first.right + 3.0 * SPACE,
            end: first.right + 3.0 * SPACE,
            line: Line::default(),
        };
        let mut starts_line = true;
        for edge in edges.chain([end]) {
            let inside = |sign: &&Sign| {
                counts(sign)
                    && !matches!(sign.kind, Kind::Bar | Kind::HeavyBar | Kind::RepeatDot)
                    && sign.x > left
                    && sign.x < edge.x
            };
            let signs: Vec<Vec<Sign>> = system
                .signs
                .iter()
                .map(|signs| signs.iter().filter(inside).cloned().collect())
                .collect();
            let music = signs
                .iter()
                .flatten()
                .any(|sign| sign.head.is_some() || matches!(sign.kind, Kind::Rest(_)));
            if music {
                let (mut bar, plain) = bar(&signs, carry, starts_line);
                if let Some(plain) = plain {
                    unmeasured.push((sheet.bars.len(), plain));
                }
                bar.before = before;
                bar.after = edge.line;
                let (x, y) = (left.max(first.left), first.top(left.max(0.0)));
                let right = edge.end.min(first.right);
                let (a, b) = back.place(page, x, y);
                let (c, d) = back.place(page, right, last.bottom(right));
                bar.place = [a, b, c, d];
                let staves = system.staves.iter();
                for (cell, staff) in bar.cells.iter_mut().zip(staves) {
                    locate(cell, staff, page, back);
                }
                sheet.bars.push(bar);
                starts_line = false;
            }
            (left, before) = (edge.end, edge.line);
        }
    }
    measure(&mut sheet.bars, unmeasured);
    ties(&mut sheet.bars);
    sheet
}

/// Whether bar lines run on between a staff and the next one.
fn joined(page: &Page, systems: &[System], most: usize) -> Vec<bool> {
    let mut joined = vec![false; most.saturating_sub(1)];
    for (index, joined) in joined.iter_mut().enumerate() {
        let (mut through, mut all) = (0, 0);
        for system in systems.iter().filter(|system| system.staves.len() == most) {
            let (above, below) = (&system.staves[index], &system.staves[index + 1]);
            for edge in edges(system) {
                let (from, to) = (above.bottom(edge.x) + 4.0, below.top(edge.x) - 4.0);
                if edge.x < above.left + 2.0 * SPACE || to <= from {
                    continue;
                }
                let count = (to - from) as usize + 1;
                let dark = (0..count).filter(|down| {
                    (-3..=3).any(|by| page.at(edge.x + by as f32, from + *down as f32) > 0.35)
                });
                all += 1;
                through += usize::from(dark.count() * 10 >= count * 9);
            }
        }
        *joined = all > 0 && through * 2 > all;
    }
    joined
}

/// Reads a bar. Its notes come a second time, as they were seen, when no meter is known.
fn bar(signs: &[Vec<Sign>], carry: &mut Carry, starts_line: bool) -> (Bar, Option<Vec<Cell>>) {
    let mut cells: Vec<Cell> = signs
        .iter()
        .zip(&carry.holding)
        .map(|(signs, holding)| events::cell(signs, holding.clef, holding.key, starts_line))
        .collect();
    agree(&mut cells, carry, starts_line);
    let expected = carry.meter.map(Meter::ticks);
    let holding = carry.holding[..cells.len()].to_vec();
    let plain = expected.is_none().then(|| cells.clone());
    let (timing, changed) = time::solve(&mut cells, expected);
    for (cell, holding) in cells.iter_mut().zip(&mut carry.holding) {
        events::pitches(cell, holding);
    }
    let bar = Bar {
        cells,
        timing,
        holding,
        meter: carry.meter,
        before: Line::default(),
        after: Line::default(),
        changed,
        starts_line,
        place: [0.0; 4],
    };
    (bar, plain)
}

/// Reads the bars before the first meter again when most of the clear ones are equally long.
fn measure(bars: &mut [Bar], unmeasured: Vec<(usize, Vec<Cell>)>) {
    let mut lengths: Vec<(i64, usize)> = Vec::new();
    let mut clear = 0;
    for bar in unmeasured.iter().filter_map(|(index, _)| bars.get(*index)) {
        let length = bar.timing.length;
        let mut staves = bar.timing.lengths().into_iter().flatten();
        if bar.changed > 0 || staves.any(|other| other != length) {
            continue;
        }
        clear += 1;
        match lengths.iter_mut().find(|(other, _)| *other == length) {
            Some((_, count)) => *count += 1,
            None => lengths.push((length, 1)),
        }
    }
    let Some((length, count)) = lengths.into_iter().max_by_key(|(_, count)| *count) else {
        return;
    };
    if count < 2 || count * 2 < clear {
        return;
    }
    for (index, mut cells) in unmeasured {
        let Some(bar) = bars.get_mut(index) else {
            continue;
        };
        (bar.timing, bar.changed) = time::solve(&mut cells, Some(length));
        for (cell, again) in bar.cells.iter_mut().zip(cells) {
            for (event, again) in cell.events.iter_mut().zip(again.events) {
                event.length = again.length;
                event.full = again.full;
            }
        }
    }
}

/// Staves change their key and their meter together, so a single one that differs was misread.
fn agree(cells: &mut [Cell], carry: &mut Carry, starts_line: bool) {
    let mut meters: Vec<(Meter, usize)> = Vec::new();
    for meter in cells.iter().filter_map(|cell| cell.meter) {
        match meters.iter_mut().find(|(other, _)| *other == meter) {
            Some((_, count)) => *count += 1,
            None => meters.push((meter, 1)),
        }
    }
    let meter = meters.into_iter().max_by_key(|(_, count)| *count);
    let meter = meter
        .filter(|(_, count)| count * 3 >= cells.len())
        .map(|(meter, _)| meter);
    if meter.is_some() {
        carry.meter = meter;
    }
    for cell in cells.iter_mut() {
        cell.meter = meter;
    }
    let changes = cells
        .iter()
        .zip(&carry.holding)
        .filter(|(cell, holding)| cell.key.is_some_and(|key| key != holding.key))
        .count();
    let known = carry.holding.iter().any(|holding| holding.key != 0);
    if changes * 2 < cells.len() && (known || !starts_line) {
        for cell in cells {
            cell.key = None;
        }
    }
}

/// Gives every note its place in the picture.
fn locate(cell: &mut Cell, staff: &Staff, page: &Page, back: &Back) {
    let place = |x: f32, y: f32| back.place(page, x, staff.top(x) + (y - staves::TOP) * staff.size);
    for event in &mut cell.events {
        for note in event
            .notes
            .iter_mut()
            .chain(event.graces.iter_mut().flat_map(|grace| &mut grace.notes))
        {
            (note.x, note.y) = place(note.x, note.y);
        }
        (event.x, event.y) = place(event.x, event.y);
    }
}

/// Joins notes of the same pitch when a bow starts at the first and ends at the second.
fn ties(bars: &mut [Bar]) {
    let mut open: Vec<(usize, i32, i8, usize, usize, usize)> = Vec::new();
    for index in 0..bars.len() {
        let (earlier, rest) = bars.split_at_mut(index);
        let Some(bar) = rest.first_mut() else { break };
        let mut coming = Vec::new();
        for staff in 0..bar.cells.len() {
            let mut order: Vec<(i64, usize)> = bar.timing.voices[staff]
                .iter()
                .flat_map(|voice| voice.events.iter().map(|(event, start)| (*start, *event)))
                .collect();
            order.sort_unstable();
            let events = &mut bar.cells[staff].events;
            let mut inner: Vec<(i64, i32, i8, usize, usize)> = Vec::new();
            for (start, event) in order {
                let end = start + events[event].length.ticks();
                for note in 0..events[event].notes.len() {
                    let own = events[event].notes[note].clone();
                    if own.bow[1] > 0.6 {
                        let near = inner
                            .iter()
                            .position(|(at, pitch, _, _, _)| *at == start && *pitch == own.pitch);
                        let far = open.iter().position(|(other, pitch, ..)| {
                            start == 0 && *other == staff && *pitch == own.pitch
                        });
                        let mut alter = None;
                        if let Some(near) = near {
                            let (_, _, before, from, place) = inner.swap_remove(near);
                            events[from].notes[place].tie_on = true;
                            alter = Some(before);
                        } else if let Some(far) = far {
                            let (_, _, before, from, chord, place) = open.swap_remove(far);
                            if let Some(bar) = earlier.get_mut(from) {
                                bar.cells[staff].events[chord].notes[place].tie_on = true;
                                alter = Some(before);
                            }
                        }
                        if let Some(alter) = alter {
                            let own = &mut events[event].notes[note];
                            own.tie_back = true;
                            if own.sign.is_none() {
                                own.alter = alter;
                            }
                        }
                    }
                    let own = &events[event].notes[note];
                    if own.bow[0] > 0.6 {
                        inner.push((end, own.pitch, own.alter, event, note));
                    }
                }
            }
            for (end, pitch, alter, event, note) in inner {
                if end >= bar.timing.length {
                    coming.push((staff, pitch, alter, index, event, note));
                }
            }
        }
        open = coming;
    }
}
