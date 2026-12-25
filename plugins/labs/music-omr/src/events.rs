//! Puts the signs of one staff together: chords with their dots, flags and accidentals, rests, clefs and keys.

use serde::{Deserialize, Serialize};

use crate::signs::{Kind, Sign};

/// Ticks of a quarter note. Enough for dotted notes in groups of three, five, seven and nine.
pub const QUARTER: i64 = 20_160;
const SHARPS: [i32; 7] = [3, 0, 4, 1, 5, 2, 6];
const FLATS: [i32; 7] = [6, 2, 5, 1, 4, 0, 3];

/// The written length of a note or a rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Length {
    /// 0 is a whole note, 1 a half, 2 a quarter, and -1 two whole notes.
    pub level: i8,
    pub dots: u8,
    /// So many notes in the time of so many.
    pub group: Option<(u8, u8)>,
}

impl Length {
    pub fn ticks(self) -> i64 {
        let whole = 4 * QUARTER;
        let plain = if self.level < 0 {
            whole << -self.level
        } else {
            whole >> self.level
        };
        let dotted = (0..=self.dots).map(|dot| plain >> dot).sum::<i64>();
        self.group.map_or(dotted, |(many, time)| {
            dotted * i64::from(time) / i64::from(many)
        })
    }
}

/// Which clef holds from a place on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clef {
    pub kind: Kind,
    /// Half spaces of its line above the lowest one.
    pub step: i32,
}

impl Clef {
    pub const TREBLE: Self = Self {
        kind: Kind::ClefG,
        step: 2,
    };
    /// The lower one of two staves for a piano usually begins with it.
    pub const BASS: Self = Self {
        kind: Kind::ClefF,
        step: 6,
    };

    fn read(sign: &Sign) -> Self {
        let places: &[i32] = match sign.kind {
            Kind::ClefF => &[6, 4, 8],
            Kind::ClefC => &[4, 6, 2, 0, 8],
            _ => &[2, 0],
        };
        let own = sign.step();
        let step = places
            .iter()
            .copied()
            .min_by_key(|place| (place - own).abs())
            .unwrap_or(own);
        Self {
            kind: sign.kind,
            step,
        }
    }

    /// Steps of the scale above the lowest C, for a place on the staff.
    pub fn pitch(self, step: i32) -> i32 {
        let own = match self.kind {
            Kind::ClefF => 24,
            Kind::ClefC => 28,
            Kind::ClefTenor => 25,
            _ => 32,
        };
        own + step - self.step
    }
}

/// One note of a chord.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub x: f32,
    pub y: f32,
    pub step: i32,
    /// Steps of the scale above the lowest C.
    pub pitch: i32,
    /// Half tones by which the note is raised.
    pub alter: i8,
    /// The accidental that stands before it.
    pub sign: Option<i8>,
    pub bow: [f32; 2],
    pub tie_on: bool,
    pub tie_back: bool,
    pub sure: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stem {
    None,
    Up,
    Down,
}

/// A chord or a rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub x: f32,
    /// Empty for a rest.
    pub notes: Vec<Note>,
    pub stem: Stem,
    pub length: Length,
    /// Rests for the whole bar, however long that is.
    pub full: bool,
    /// Short notes before the chord that take no time of their own.
    pub graces: Vec<Event>,
    /// Chances of each number of flags; all 0 when the head already says how long it is.
    pub flags: [f32; 5],
    /// How sure the network is of a dot that was dropped.
    pub doubt: f32,
    pub y: f32,
    pub sure: f32,
}

impl Event {
    pub fn is_rest(&self) -> bool {
        self.notes.is_empty()
    }
}

/// The time that a bar takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Meter {
    pub beats: u16,
    pub unit: u16,
}

impl Meter {
    pub fn ticks(self) -> i64 {
        4 * QUARTER * i64::from(self.beats) / i64::from(self.unit)
    }
}

/// The number of a group of notes, and where it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Number {
    pub x: f32,
    pub y: f32,
    pub three: bool,
}

/// One staff between two bar lines.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cell {
    pub events: Vec<Event>,
    pub numbers: Vec<Number>,
    /// Clefs that hold from a place on.
    pub clefs: Vec<(f32, Clef)>,
    /// Sharps, or flats below 0, that are written at the start of the bar.
    pub key: Option<i8>,
    pub meter: Option<Meter>,
}

/// The state of a staff that lasts over bar lines.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Holding {
    pub clef: Clef,
    pub key: i8,
}

/// Reads the signs between two bar lines. `first` says that a new line of music starts here.
pub fn cell(signs: &[Sign], clef: Clef, key: i8, first: bool) -> Cell {
    let mut cell = Cell::default();
    let clefs = signs
        .iter()
        .filter(|sign| {
            matches!(
                sign.kind,
                Kind::ClefG | Kind::ClefF | Kind::ClefC | Kind::ClefTenor
            )
        })
        .map(|sign| (sign.x, Clef::read(sign)));
    cell.clefs = clefs.collect();
    let heads: Vec<&Sign> = signs.iter().filter(|sign| sign.head.is_some()).collect();
    let begin = signs
        .iter()
        .filter(|sign| sign.head.is_some() || matches!(sign.kind, Kind::Rest(_)))
        .map(|sign| sign.x)
        .fold(f32::MAX, f32::min);
    let front = match cell.clefs.first() {
        Some((x, clef)) if *x < begin => *clef,
        _ => clef,
    };
    cell.meter = meter(signs, begin);
    let mut used = vec![false; signs.len()];
    cell.key = self::key(signs, &heads, begin, front, key, &mut used).or(first.then_some(0));
    let mut chords = chords(&heads);
    for (index, sign) in signs.iter().enumerate() {
        if let Kind::Rest(level) = sign.kind {
            chords.push(Event {
                x: sign.x,
                y: sign.y,
                notes: Vec::new(),
                stem: Stem::None,
                length: Length {
                    level: level as i8,
                    dots: 0,
                    group: None,
                },
                full: false,
                graces: Vec::new(),
                flags: [0.0; 5],
                doubt: 0.0,
                sure: sign.sure,
            });
        }
        let alter = match sign.kind {
            Kind::Sharp => 1,
            Kind::Flat => -1,
            Kind::Natural => 0,
            Kind::DoubleSharp => 2,
            Kind::DoubleFlat => -2,
            _ => continue,
        };
        if !used[index] && sign.sure > 0.35 {
            accidental(&mut chords, sign, alter);
        }
    }
    chords.sort_by(|a, b| a.x.total_cmp(&b.x));
    dots(&mut chords, signs);
    cell.events = attach_graces(chords);
    if let [only] = cell.events.as_mut_slice() {
        only.full = only.is_rest() && only.length.level <= 0;
    }
    cell.numbers = signs
        .iter()
        .filter(|sign| matches!(sign.kind, Kind::Three | Kind::Group) && sign.sure > 0.4)
        .map(|sign| Number {
            x: sign.x,
            y: sign.y,
            three: sign.kind == Kind::Three,
        })
        .collect();
    cell
}

fn meter(signs: &[Sign], begin: f32) -> Option<Meter> {
    let mut rows = [Vec::new(), Vec::new()];
    for sign in signs.iter().filter(|sign| sign.x < begin) {
        match sign.kind {
            Kind::Common => return Some(Meter { beats: 4, unit: 4 }),
            Kind::Cut => return Some(Meter { beats: 2, unit: 2 }),
            Kind::Digit(digit) if (0..=8).contains(&sign.step()) => {
                rows[usize::from(sign.step() < 4)].push(digit);
            }
            _ => {}
        }
    }
    let number = |row: &[u8]| {
        row.iter().fold(0_u16, |sum, digit| {
            sum.saturating_mul(10) + u16::from(*digit)
        })
    };
    let meter = Meter {
        beats: number(&rows[0]),
        unit: number(&rows[1]),
    };
    let fits = (1..=32).contains(&meter.beats) && [1, 2, 4, 8, 16, 32].contains(&meter.unit);
    fits.then_some(meter)
}

/// Whether an accidental stands right before a note on its own line.
fn belongs(sign: &Sign, heads: &[&Sign]) -> bool {
    heads.iter().any(|head| {
        let apart = head.x - sign.x;
        head.step() == sign.step() && (5.0..19.0).contains(&apart)
    })
}

/// Reads the key at the start of a bar: accidentals in the order that keys have.
fn key(
    signs: &[Sign],
    heads: &[&Sign],
    begin: f32,
    clef: Clef,
    before: i8,
    used: &mut [bool],
) -> Option<i8> {
    let mut found = [Vec::new(), Vec::new(), Vec::new()];
    for (index, sign) in signs.iter().enumerate() {
        let kind = match sign.kind {
            Kind::Sharp => 0,
            Kind::Flat => 1,
            Kind::Natural => 2,
            _ => continue,
        };
        if sign.x < begin && sign.sure > 0.3 {
            found[kind].push(index);
        }
    }
    let count = |indexes: &[usize], order: &[i32]| {
        let fits = indexes.iter().zip(order).take_while(|(index, letter)| {
            let sign = &signs[**index];
            clef.pitch(sign.step()).rem_euclid(7) == **letter && !belongs(sign, heads)
        });
        fits.count()
    };
    let sharps = count(&found[0], &SHARPS);
    let flats = count(&found[1], &FLATS);
    let (size, key) = if sharps >= flats {
        (sharps, sharps as i8)
    } else {
        (flats, -(flats as i8))
    };
    if size > 0 {
        let own = &found[usize::from(key < 0)];
        for index in own[..size].iter().chain(&found[2]) {
            used[*index] = !belongs(&signs[*index], heads) || own[..size].contains(index);
        }
        return Some(key);
    }
    let order = if before > 0 { &SHARPS } else { &FLATS };
    let gone = found[2].iter().filter(|index| {
        let sign = &signs[**index];
        let letter = clef.pitch(sign.step()).rem_euclid(7);
        let own = &order[..usize::from(before.unsigned_abs().min(7))];
        own.contains(&letter) && !belongs(sign, heads)
    });
    let gone: Vec<usize> = gone.copied().collect();
    if before != 0 && !gone.is_empty() && gone.len() == found[2].len() {
        for index in gone {
            used[index] = true;
        }
        return Some(0);
    }
    None
}

fn chords(heads: &[&Sign]) -> Vec<Event> {
    let mut chords: Vec<(Event, Kind)> = Vec::new();
    for sign in heads {
        let Some(head) = &sign.head else { continue };
        let stem = match sign.kind {
            Kind::Whole | Kind::Breve => Stem::None,
            _ if head.stem[1] >= head.stem[2] => Stem::Up,
            _ => Stem::Down,
        };
        let step = sign.step();
        let note = Note {
            x: sign.x,
            y: sign.y,
            step,
            pitch: step,
            alter: 0,
            sign: None,
            bow: head.bow,
            tie_on: false,
            tie_back: false,
            sure: sign.sure,
        };
        let place = chords.iter().rposition(|(chord, kind)| {
            let apart = (chord.x - sign.x).abs();
            let next = |note: &Note| (note.step - step).abs() == 1;
            let again = |note: &Note| note.step == step;
            *kind == sign.kind
                && chord.stem == stem
                && !chord.notes.iter().any(again)
                && (apart < 6.5 || (apart < 15.0 && chord.notes.iter().any(next)))
        });
        if let Some(place) = place {
            let chord = &mut chords[place].0;
            chord.notes.push(note);
            for (sum, more) in chord.flags.iter_mut().zip(head.flags) {
                *sum += more;
            }
            continue;
        }
        let level = match sign.kind {
            Kind::Breve => -1,
            Kind::Whole => 0,
            Kind::Half => 1,
            _ => 2,
        };
        let event = Event {
            x: sign.x,
            y: sign.y,
            notes: vec![note],
            stem,
            length: Length {
                level,
                dots: 0,
                group: None,
            },
            full: false,
            graces: Vec::new(),
            flags: if level == 2 { head.flags } else { [0.0; 5] },
            doubt: 0.0,
            sure: sign.sure,
        };
        chords.push((event, sign.kind));
    }
    let finish = |(mut chord, kind): (Event, Kind)| {
        let count = chord.notes.len() as f32;
        chord.notes.sort_by_key(|note| note.step);
        if chord.length.level == 2 {
            chord.flags = chord.flags.map(|value| value / count);
            let best = (0..5).max_by(|a, b| chord.flags[*a].total_cmp(&chord.flags[*b]));
            chord.length.level += best.unwrap_or(0) as i8;
        } else {
            chord.flags = [0.0; 5];
        }
        chord.full = kind == Kind::Grace;
        chord
    };
    chords.into_iter().map(finish).collect()
}

fn accidental(chords: &mut [Event], sign: &Sign, alter: i8) {
    let step = sign.step();
    let notes = chords.iter_mut().flat_map(|chord| chord.notes.iter_mut());
    let nearest = notes
        .filter(|note| (4.0..46.0).contains(&(note.x - sign.x)))
        .filter(|note| (note.y - sign.y).abs() < 4.2 || note.step == step)
        .min_by(|a, b| {
            let cost = |note: &Note| note.x + 3.0 * (note.y - sign.y).abs();
            cost(a).total_cmp(&cost(b))
        });
    if let Some(note) = nearest {
        note.sign = Some(alter);
    }
}

fn dots(chords: &mut [Event], signs: &[Sign]) {
    let mut places: Vec<Vec<f32>> = vec![Vec::new(); chords.len()];
    for sign in signs.iter().filter(|sign| sign.kind == Kind::Dot) {
        let mut best = (f32::MAX, None);
        for (index, chord) in chords.iter().enumerate().filter(|(_, chord)| !chord.full) {
            let mut try_out = |x: f32, away: f32| {
                let apart = sign.x - x;
                if (5.0..33.0).contains(&apart) && away < 4.0 {
                    let cost = apart + 2.0 * away;
                    if cost < best.0 {
                        best = (cost, Some(index));
                    }
                }
            };
            if chord.is_rest() {
                try_out(chord.x, ((chord.y - sign.y).abs() - 9.0).max(0.0));
            }
            for note in &chord.notes {
                let away = if note.step % 2 == 0 {
                    ((note.y - sign.y).abs() - 5.0).abs()
                } else {
                    (note.y - sign.y).abs()
                };
                try_out(note.x, away);
            }
        }
        let Some(index) = best.1 else { continue };
        if sign.sure > 0.4 {
            if places[index].iter().all(|x| (x - sign.x).abs() > 3.0) {
                places[index].push(sign.x);
            }
        } else {
            chords[index].doubt = chords[index].doubt.max(sign.sure);
        }
    }
    for (chord, places) in chords.iter_mut().zip(places) {
        chord.length.dots = places.len().min(3) as u8;
    }
}

/// Moves the small notes to the chord that follows them.
fn attach_graces(chords: Vec<Event>) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::with_capacity(chords.len());
    let mut waiting: Vec<Event> = Vec::new();
    for mut chord in chords {
        if chord.full {
            chord.full = false;
            chord.length.level = chord.length.level.max(3);
            waiting.push(chord);
        } else {
            if !chord.is_rest() {
                chord.graces = std::mem::take(&mut waiting);
            }
            events.push(chord);
        }
    }
    if let Some(last) = events.iter_mut().rev().find(|event| !event.is_rest()) {
        if last.graces.is_empty() {
            last.graces = waiting;
        }
    }
    events
}

/// Gives every note of a bar its pitch: the clef, then the key, then the accidentals before it.
pub fn pitches(cell: &mut Cell, holding: &mut Holding) {
    if let Some(key) = cell.key {
        holding.key = key;
    }
    let raised = |pitch: i32, key: i8| -> i8 {
        let letter = pitch.rem_euclid(7);
        let count = usize::from(key.unsigned_abs().min(7));
        if key > 0 && SHARPS[..count].contains(&letter) {
            1
        } else if key < 0 && FLATS[..count].contains(&letter) {
            -1
        } else {
            0
        }
    };
    let mut written: Vec<(i32, i8)> = Vec::new();
    let mut clefs = cell.clefs.iter().peekable();
    for event in &mut cell.events {
        while let Some((_, clef)) = clefs.next_if(|(x, _)| *x < event.x) {
            holding.clef = *clef;
        }
        let clef = holding.clef;
        let mut name = |note: &mut Note| {
            note.pitch = clef.pitch(note.step);
            if let Some(alter) = note.sign {
                written.retain(|(pitch, _)| *pitch != note.pitch);
                written.push((note.pitch, alter));
            }
            let own = written.iter().find(|(pitch, _)| *pitch == note.pitch);
            note.alter = own.map_or_else(|| raised(note.pitch, holding.key), |(_, alter)| *alter);
        };
        for grace in &mut event.graces {
            grace.notes.iter_mut().for_each(&mut name);
        }
        event.notes.iter_mut().for_each(&mut name);
    }
    for (_, clef) in clefs {
        holding.clef = *clef;
    }
}
