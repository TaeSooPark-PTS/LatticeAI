//! Finds out when every note of a bar sounds, from the places and lengths of all notes that stand below each other.

use crate::events::{Cell, Event, Length, Number, Stem, QUARTER};

/// Notes that stand this close to each other sound together, in pixels.
const COLUMN: f32 = 6.5;
const VOICES: usize = 4;

/// Notes of one staff that follow each other without a gap.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Voice {
    /// Places in the events of the staff, and when they start.
    pub events: Vec<(usize, i64)>,
    pub end: i64,
    stem: Option<Stem>,
}

/// A bar of all staves that are played together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Timing {
    /// Voices of each staff.
    pub voices: Vec<Vec<Voice>>,
    pub length: i64,
    /// Ticks that nobody fills although others play on.
    gaps: i64,
    /// Notes that start before the note ahead of them has ended.
    clashes: usize,
}

impl Timing {
    /// Length of each staff; none for a staff that rests all the time.
    pub fn lengths(&self) -> Vec<Option<i64>> {
        self.voices
            .iter()
            .map(|voices| voices.iter().map(|voice| voice.end).max())
            .collect()
    }

    /// How little the bar makes sense; 0 when everything adds up.
    fn trouble(&self, expected: Option<i64>) -> f32 {
        let beats = |ticks: i64| ticks as f32 / (QUARTER / 2) as f32;
        let mut sum = beats(self.gaps).min(12.0) * 0.8 + self.clashes as f32 * 2.0;
        let ends: Vec<i64> = self
            .voices
            .iter()
            .flatten()
            .map(|voice| voice.end)
            .collect();
        let target = expected.unwrap_or(self.length);
        let together = ends.iter().all(|end| *end == self.length);
        if together && self.length != target {
            return sum + 1.5 + (beats((self.length - target).abs()) * 0.3).min(2.0);
        }
        for end in ends {
            if end != target {
                sum += 1.0 + beats((end - target).abs()).min(4.0) * 0.5;
            }
        }
        sum
    }
}

/// Puts the events of a bar in order of time.
pub fn arrange(cells: &[Cell]) -> Timing {
    let mut order: Vec<(f32, usize, usize)> = Vec::new();
    for (staff, cell) in cells.iter().enumerate() {
        for (index, event) in cell.events.iter().enumerate() {
            if !event.full {
                order.push((event.x, staff, index));
            }
        }
    }
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut timing = Timing {
        voices: vec![Vec::new(); cells.len()],
        ..Timing::default()
    };
    let mut now = 0;
    let mut rest = order.as_slice();
    while let Some(first) = rest.first() {
        let count = rest
            .iter()
            .take_while(|(x, _, _)| x - first.0 < COLUMN)
            .count();
        let (column, later) = rest.split_at(count);
        rest = later;
        now = moment(&timing, cells, column, now);
        for (_, staff, index) in column {
            let event = &cells[*staff].events[*index];
            place(&mut timing, *staff, *index, event, now);
        }
    }
    let ends = timing.voices.iter().flatten().map(|voice| voice.end);
    timing.length = ends.max().unwrap_or(0);
    timing
}

/// The moment that fits most of the notes of a column: when the notes before them end.
fn moment(timing: &Timing, cells: &[Cell], column: &[(f32, usize, usize)], now: i64) -> i64 {
    let mut choices: Vec<i64> = timing
        .voices
        .iter()
        .flatten()
        .map(|voice| voice.end)
        .filter(|end| *end >= now)
        .collect();
    if now == 0 {
        choices.push(0);
    }
    choices.sort_unstable();
    choices.dedup();
    let mut best = (f32::MIN, now);
    for choice in choices {
        let mut score = 0.0;
        for (_, staff, index) in column {
            let event = &cells[*staff].events[*index];
            let voices = &timing.voices[*staff];
            score += if voices.is_empty() {
                if choice == 0 {
                    1.0
                } else {
                    -0.5
                }
            } else {
                voices
                    .iter()
                    .filter(|voice| voice.end == choice)
                    .map(|voice| if alike(voice, event) { 1.5 } else { 0.8 })
                    .fold(-0.5, f32::max)
            };
            let left = voices
                .iter()
                .filter(|voice| voice.end < choice && voice.end >= now);
            score -= 0.45 * left.count() as f32;
        }
        let waiting = timing.voices.iter().flatten();
        score -= 0.2 * waiting.filter(|voice| voice.end < choice).count() as f32;
        if score > best.0 + 1e-4 {
            best = (score, choice);
        }
    }
    best.1
}

fn alike(voice: &Voice, event: &Event) -> bool {
    voice.stem.is_none() || event.stem == Stem::None || voice.stem == Some(event.stem)
}

fn place(timing: &mut Timing, staff: usize, index: usize, event: &Event, now: i64) {
    let voices = &mut timing.voices[staff];
    let end = now + event.length.ticks();
    let ready = |voice: &Voice| voice.end == now;
    let own = voices
        .iter()
        .position(|voice| ready(voice) && alike(voice, event))
        .or_else(|| voices.iter().position(ready));
    let own = own.or_else(|| {
        let late = |voice: &Voice| voice.end < now && alike(voice, event);
        voices.iter().position(late)
    });
    let place = match own {
        Some(place) => place,
        None if voices.is_empty() || (now == 0 && voices.len() < VOICES) => {
            voices.push(Voice::default());
            voices.len() - 1
        }
        None => {
            timing.clashes += 1;
            let nearest = (0..voices.len())
                .min_by_key(|voice| (!alike(&voices[*voice], event), voices[*voice].end));
            if voices.len() < VOICES {
                voices.push(Voice::default());
                voices.len() - 1
            } else {
                nearest.unwrap_or(0)
            }
        }
    };
    let voice = &mut voices[place];
    if voice.end < now {
        timing.gaps += now - voice.end;
    }
    if event.stem != Stem::None {
        voice.stem = Some(voice.stem.unwrap_or(event.stem));
    }
    voice.events.push((index, now));
    voice.end = end.max(voice.end);
}

/// A reading of a group of notes under one number.
#[derive(Debug, Clone, PartialEq)]
struct Group {
    events: Vec<usize>,
    many: u8,
    time: u8,
    cost: f32,
}

/// Notes that can belong to a number, best first.
fn groups(cell: &Cell, number: Number) -> Vec<Group> {
    let mut found: Vec<Group> = Vec::new();
    let streams: [&dyn Fn(&Event) -> bool; 3] = [
        &|event| event.stem != Stem::Down,
        &|event| event.stem != Stem::Up,
        &|_| true,
    ];
    for (mixed, stream) in streams.iter().enumerate() {
        let own: Vec<usize> = (0..cell.events.len())
            .filter(|index| {
                let event = &cell.events[*index];
                !event.full && event.length.group.is_none() && stream(event)
            })
            .collect();
        for start in 0..own.len() {
            for end in start + 2..=own.len().min(start + 15) {
                let events = &own[start..end];
                let (first, last) = (
                    &cell.events[events[0]],
                    &cell.events[events[end - start - 1]],
                );
                let middle = (first.x + last.x) / 2.0;
                let away = (middle - number.x).abs();
                if away > 13.0 {
                    continue;
                }
                let lengths = || events.iter().map(|index| cell.events[*index].length);
                let sum: i64 = lengths().map(Length::ticks).sum();
                let units = |unit: i64| (sum % unit == 0).then_some(sum / unit);
                let levels = lengths().map(|length| length.level);
                let (Some(low), Some(high)) = (levels.clone().min(), levels.max()) else {
                    continue;
                };
                if high - low > 2 {
                    continue;
                }
                let mut cost = away * 0.25 + f32::from(high - low) * 0.6;
                if mixed == 2 {
                    cost += 0.5;
                }
                let plain = |level: i8| Length {
                    level,
                    dots: 0,
                    group: None,
                };
                let choice = if number.three {
                    let fits = |level: i8| units(plain(level).ticks()) == Some(3);
                    cost += (events.len() as f32 - 3.0).abs() * 0.6;
                    (low..=high.min(low + 1)).any(fits).then_some((3, 2))
                } else {
                    match units(plain(high).ticks()) {
                        Some(2) if events.len() == 2 => Some((2, 3)),
                        Some(many @ (5..=7)) => Some((many as u8, 4)),
                        Some(many @ (9..=15)) => Some((many as u8, 8)),
                        Some(4) => Some((4, 3)),
                        _ => None,
                    }
                };
                if let Some((many, time)) = choice {
                    found.push(Group {
                        events: events.to_vec(),
                        many,
                        time,
                        cost,
                    });
                }
            }
        }
    }
    found.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    let mut kept: Vec<Group> = Vec::new();
    for group in found {
        if kept.iter().all(|other| other.events != group.events) && kept.len() < 5 {
            kept.push(group);
        }
    }
    kept
}

/// Other readings of some notes of one staff.
struct Change {
    staff: usize,
    lengths: Vec<(usize, Length)>,
    /// A rest that holds for the whole bar.
    full: Option<usize>,
}

impl Change {
    fn one(staff: usize, index: usize, length: Length) -> Self {
        Self {
            staff,
            lengths: vec![(index, length)],
            full: None,
        }
    }

    fn group(cells: &[Cell], staff: usize, events: &[usize], group: Option<(u8, u8)>) -> Self {
        let length = |index: &usize| {
            let length = cells[staff].events[*index].length;
            (*index, Length { group, ..length })
        };
        Self {
            staff,
            lengths: events.iter().map(length).collect(),
            full: None,
        }
    }

    /// Puts the change into the notes, and keeps what was there.
    fn swap(&mut self, cells: &mut [Cell]) {
        let events = &mut cells[self.staff].events;
        for (index, length) in &mut self.lengths {
            std::mem::swap(&mut events[*index].length, length);
        }
        if let Some(index) = self.full {
            events[index].full = !events[index].full;
        }
    }
}

/// Finds the times of a bar. When they don't add up, reads the least certain signs in another way.
pub fn solve(cells: &mut [Cell], expected: Option<i64>) -> (Timing, usize) {
    number(cells, expected);
    let mut trouble = arrange(cells).trouble(expected);
    let mut changed = 0;
    while trouble > 0.0 && changed < 6 {
        let mut best: Option<(f32, f32, Change)> = None;
        for (mut change, cost) in changes(cells) {
            change.swap(cells);
            let left = arrange(cells).trouble(expected);
            change.swap(cells);
            let value = left + cost;
            if value < trouble - 0.05 && best.as_ref().is_none_or(|best| value < best.0) {
                best = Some((value, left, change));
            }
        }
        let Some((_, left, mut change)) = best else {
            break;
        };
        change.swap(cells);
        trouble = left;
        changed += 1;
    }
    (arrange(cells), changed)
}

/// Finds the notes that belong to each number of a group.
fn number(cells: &mut [Cell], expected: Option<i64>) {
    let mut chosen: Vec<(usize, Number, Option<Vec<usize>>)> = Vec::new();
    for staff in 0..cells.len() {
        for number in cells[staff].numbers.clone() {
            let best = groups(&cells[staff], number).into_iter().next();
            if let Some(best) = &best {
                let group = Some((best.many, best.time));
                Change::group(cells, staff, &best.events, group).swap(cells);
            }
            chosen.push((staff, number, best.map(|best| best.events)));
        }
    }
    for (staff, number, events) in chosen {
        if arrange(cells).trouble(expected) <= 0.0 {
            return;
        }
        if let Some(events) = events {
            Change::group(cells, staff, &events, None).swap(cells);
        }
        let choices = groups(&cells[staff], number).into_iter().map(|group| {
            let mut change =
                Change::group(cells, staff, &group.events, Some((group.many, group.time)));
            change.swap(cells);
            let value = arrange(cells).trouble(expected) + group.cost * 0.4;
            change.swap(cells);
            (value, change)
        });
        let best = choices.min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, mut change)) = best {
            change.swap(cells);
        }
    }
}

/// Everything that could be read in another way, and how unlikely that is.
fn changes(cells: &[Cell]) -> Vec<(Change, f32)> {
    let mut found = Vec::new();
    for (staff, cell) in cells.iter().enumerate() {
        for (index, event) in cell
            .events
            .iter()
            .enumerate()
            .filter(|(_, event)| !event.full)
        {
            let length = event.length;
            let mut offer = |length: Length, cost: f32| {
                found.push((Change::one(staff, index, length), cost));
            };
            if length.dots > 0 {
                let dots = length.dots - 1;
                offer(Length { dots, ..length }, 1.3);
            } else {
                let cost = if event.doubt > 0.03 {
                    0.4 - 0.35 * event.doubt.ln()
                } else {
                    2.4
                };
                offer(Length { dots: 1, ..length }, cost);
            }
            if length.level >= 2 && !event.is_rest() {
                let own = event.flags[(length.level - 2).clamp(0, 4) as usize].max(1e-4);
                for (count, chance) in event.flags.iter().enumerate() {
                    let level = 2 + count as i8;
                    if level != length.level && *chance > 1e-4 {
                        let cost = 0.4 + 0.35 * (own / chance).ln().max(0.0);
                        offer(Length { level, ..length }, cost);
                    }
                }
            } else if length.level < 6 {
                for level in [length.level - 1, length.level + 1] {
                    if (0..=6).contains(&level) {
                        offer(Length { level, ..length }, 2.2);
                    }
                }
            }
            if let Some(group) = length.group {
                let events: Vec<usize> = (index..cell.events.len())
                    .take_while(|other| cell.events[*other].length.group == Some(group))
                    .collect();
                let first = index == 0 || cell.events[index - 1].length.group != Some(group);
                if first {
                    found.push((Change::group(cells, staff, &events, None), 1.8));
                }
            }
            if event.is_rest() && length.level == 0 {
                let change = Change {
                    staff,
                    lengths: Vec::new(),
                    full: Some(index),
                };
                found.push((change, 0.3));
            }
        }
        unwritten(cells, staff, &mut found);
    }
    found
}

/// Groups whose number was left out, as printers do after the first few.
fn unwritten(cells: &[Cell], staff: usize, found: &mut Vec<(Change, f32)>) {
    let cell = &cells[staff];
    let known = cell.events.iter().any(|event| event.length.group.is_some());
    for stem in [Stem::Up, Stem::Down] {
        let own: Vec<usize> = (0..cell.events.len())
            .filter(|index| {
                let event = &cell.events[*index];
                !event.full && (event.stem == stem || event.stem == Stem::None)
            })
            .collect();
        for (size, group) in [(3, (3, 2)), (6, (3, 2)), (6, (6, 4)), (12, (3, 2))] {
            for events in own.windows(size) {
                let length = cell.events[events[0]].length;
                let same = |index: &usize| {
                    let event = &cell.events[*index];
                    event.length == length && !event.is_rest()
                };
                if length.level >= 3 && length.group.is_none() && events.iter().all(same) {
                    let cost = if known { 1.0 } else { 1.7 };
                    let change = Change::group(cells, staff, events, Some(group));
                    found.push((change, cost + if group.0 == 6 { 0.1 } else { 0.0 }));
                }
            }
        }
    }
}
