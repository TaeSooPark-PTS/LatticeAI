//! The music of all pages together: what is kept, which bars look wrong, and how it sounds.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::events::{Clef, Event, Holding, Length, Meter, Stem, QUARTER};
use crate::piece::{Bar, Carry, Line, Sheet};

/// A note as it is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tone {
    /// Steps of the scale above the lowest C.
    pub pitch: i32,
    pub alter: i8,
    /// The accidental that stands before it.
    pub sign: Option<i8>,
    pub tie_on: bool,
    pub tie_back: bool,
    /// Place of the head in the picture.
    pub at: [f32; 2],
    pub sure: f32,
}

impl Tone {
    /// The key of a piano, where 60 is the middle C.
    pub fn midi(&self) -> i32 {
        const HALVES: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
        let letter = HALVES[self.pitch.rem_euclid(7) as usize];
        12 * (self.pitch.div_euclid(7) + 1) + letter + i32::from(self.alter)
    }
}

/// A chord, or a rest when it has no notes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Ticks after the start of the bar.
    pub start: i64,
    pub length: Length,
    pub notes: Vec<Tone>,
    /// Short notes before the chord, each with its length.
    pub graces: Vec<(Length, Vec<Tone>)>,
    pub stem: Stem,
}

/// Why a bar should be looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Doubt {
    /// The notes take less time than the bar has.
    Short,
    /// The notes take more time than the bar has.
    Long,
    /// The staves do not end together.
    Uneven,
    /// Signs were read in another way so that the times add up.
    Guessed,
    /// Fewer staves than elsewhere. It is not known which ones they are.
    Staves,
}

/// A bar of all staves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub page: usize,
    /// Left, top, right and bottom in the picture of the page.
    pub place: [f32; 4],
    /// Voices of each staff.
    pub staves: Vec<Vec<Vec<Item>>>,
    /// Clef and key of each staff at the start.
    pub holding: Vec<Holding>,
    /// Clefs that come later in the bar, each with its time.
    pub clefs: Vec<Vec<(i64, Clef)>>,
    pub meter: Option<Meter>,
    pub before: Line,
    pub after: Line,
    pub starts_line: bool,
    pub changed: usize,
    /// Ticks until the last staff ends.
    pub length: i64,
    /// Whether all staves that have notes end together.
    pub even: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Score {
    pub pages: Vec<[usize; 2]>,
    pub staves: usize,
    /// Whether bar lines run through between each staff and the next.
    pub joined: Vec<bool>,
    pub measures: Vec<Measure>,
    pub carry: Carry,
}

/// How a bar stands in the piece.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Verdict {
    /// Number as people count bars; a pickup is 0.
    pub number: usize,
    /// The bar is shorter on purpose: a pickup, or a part of a bar that a line splits.
    pub part: bool,
    pub doubts: Vec<Doubt>,
}

/// A note as it is heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sound {
    /// Ticks after the start of the piece.
    pub start: i64,
    pub long: i64,
    /// The key of a piano, where 60 is the middle C.
    pub key: i32,
    pub staff: usize,
    pub bar: usize,
    /// Place of the head in the picture of its page.
    pub at: [f32; 2],
}

fn tones(event: &Event) -> Vec<Tone> {
    let notes = event.notes.iter().map(|note| Tone {
        pitch: note.pitch,
        alter: note.alter,
        sign: note.sign,
        tie_on: note.tie_on,
        tie_back: note.tie_back,
        at: [note.x, note.y],
        sure: note.sure,
    });
    notes.collect()
}

fn measure(bar: &Bar, page: usize) -> Measure {
    let staves = bar.cells.iter().zip(&bar.timing.voices);
    let staves = staves.map(|(cell, voices)| {
        let item = |(event, start): &(usize, i64)| {
            let event = &cell.events[*event];
            Item {
                start: *start,
                length: event.length,
                notes: tones(event),
                graces: event
                    .graces
                    .iter()
                    .map(|grace| (grace.length, tones(grace)))
                    .collect(),
                stem: event.stem,
            }
        };
        let voices = voices
            .iter()
            .map(|voice| voice.events.iter().map(item).collect());
        voices.collect()
    });
    let clefs = bar.cells.iter().zip(&bar.timing.voices);
    let clefs = clefs.map(|(cell, voices)| {
        let begin = cell.clefs.iter().map(|(x, clef)| {
            let later = voices.iter().flat_map(|voice| &voice.events);
            let later = later.filter(|(event, _)| cell.events[*event].x > *x);
            let start = later.map(|(_, start)| *start).min();
            (start.unwrap_or(bar.timing.length), *clef)
        });
        begin.collect()
    });
    let lengths: Vec<i64> = bar.timing.lengths().into_iter().flatten().collect();
    let mut measure = Measure {
        page,
        place: bar.place,
        staves: staves.collect(),
        holding: bar.holding.clone(),
        clefs: clefs.collect(),
        meter: bar.meter,
        before: bar.before,
        after: bar.after,
        starts_line: bar.starts_line,
        changed: bar.changed,
        length: bar.timing.length,
        even: lengths.windows(2).all(|two| two[0] == two[1]),
    };
    for (staff, cell) in bar.cells.iter().enumerate() {
        let holding = &mut measure.holding[staff];
        if let Some(key) = cell.key {
            holding.key = key;
        }
        measure.clefs[staff].retain(|(start, clef)| {
            if *start == 0 {
                holding.clef = *clef;
            }
            *start > 0
        });
    }
    measure
}

impl Measure {
    /// The time that the meter gives, or the time that the notes take.
    pub fn expected(&self) -> i64 {
        self.meter.map_or(self.length, Meter::ticks)
    }

    fn empty(&self) -> bool {
        self.staves.iter().all(Vec::is_empty)
    }

    fn short(&self) -> bool {
        !self.empty() && self.even && self.length < self.expected()
    }

    /// The time that the bar takes when it is played.
    pub fn lasts(&self) -> i64 {
        if self.empty() {
            self.expected()
        } else {
            self.length
        }
    }
}

impl Score {
    /// The music of one page. `carry` is what holds after its last bar.
    pub fn page(sheet: &Sheet, carry: Carry) -> Self {
        Self {
            pages: vec![[sheet.wide, sheet.high]],
            staves: sheet.staves,
            joined: sheet.joined.clone(),
            measures: sheet.bars.iter().map(|bar| measure(bar, 0)).collect(),
            carry,
        }
    }

    /// Puts the pages of another score behind the own ones.
    pub fn add(&mut self, other: Self) {
        let page = self.pages.len();
        self.pages.extend(other.pages);
        if other.staves > self.staves {
            self.staves = other.staves;
            self.joined = other.joined;
        }
        let bars = other.measures.into_iter().map(|bar| Measure {
            page: page + bar.page,
            ..bar
        });
        self.measures.extend(bars);
        self.carry = other.carry;
    }

    /// Looks at every bar beside its neighbours. A short bar is fine where music has one: at the
    /// very start, at the end when it completes the start, and where a line or a phrase splits a bar
    /// in two.
    pub fn verdicts(&self) -> Vec<Verdict> {
        let bars = &self.measures;
        let mut parts = vec![false; bars.len()];
        let mut pickup: Option<i64> = None;
        for (index, bar) in bars.iter().enumerate() {
            let before = index.checked_sub(1).map(|before| &bars[before]);
            let ends = |line: &Line| line.heavy || line.double || line.back;
            let begins = before.is_none_or(|before| before.after.heavy && !before.after.back);
            if begins {
                pickup = None;
            }
            if !bar.short() || parts[index] {
                continue;
            }
            let after = bars.get(index + 1);
            let missing = bar.expected() - bar.length;
            if begins {
                pickup = Some(missing);
                parts[index] = true;
                continue;
            }
            let pair = after.filter(|after| {
                let split = ends(&bar.after) || after.before.forward || after.starts_line;
                let fits = after.short() && after.length == missing && after.meter == bar.meter;
                fits && (split || pickup == Some(bar.length))
            });
            if pair.is_some() {
                parts[index] = true;
                parts[index + 1] = true;
            } else if pickup == Some(bar.length) && (ends(&bar.after) || after.is_none()) {
                parts[index] = true;
            }
        }
        let mut number = 0;
        let mut half = false;
        let verdicts = bars.iter().enumerate().map(|(index, bar)| {
            let second = parts[index] && half;
            half = parts[index] && !second && index > 0 && parts.get(index + 1) == Some(&true);
            if !(second || index == 0 && parts[0]) {
                number += 1;
            }
            let mut doubts = Vec::new();
            if !bar.empty() && !parts[index] {
                if !bar.even {
                    doubts.push(Doubt::Uneven);
                } else if bar.length < bar.expected() {
                    doubts.push(Doubt::Short);
                } else if bar.length > bar.expected() {
                    doubts.push(Doubt::Long);
                }
            }
            if bar.changed > 0 {
                doubts.push(Doubt::Guessed);
            }
            if bar.staves.len() < self.staves {
                doubts.push(Doubt::Staves);
            }
            Verdict {
                number,
                part: parts[index],
                doubts,
            }
        });
        verdicts.collect()
    }

    /// The order in which the bars are played: what stands between repeat signs comes twice.
    fn order(&self) -> Vec<usize> {
        let mut order = Vec::new();
        let (mut from, mut index, mut done) = (0, 0, None);
        while let Some(bar) = self.measures.get(index) {
            let opens = index > 0 && self.measures[index - 1].after.forward;
            if (bar.before.forward || opens) && done.is_none_or(|done| done < index) {
                from = index;
            }
            order.push(index);
            if bar.after.back && done.is_none_or(|done| done < index) {
                done = Some(index);
                index = from;
                continue;
            }
            if done == Some(index) {
                from = index + 1;
            }
            index += 1;
        }
        order
    }

    /// All sounds of the piece in order, and for each bar that is played its place in the score
    /// and its start.
    pub fn sounds(&self) -> (Vec<Sound>, Vec<(usize, i64)>) {
        let mut sounds: Vec<Sound> = Vec::new();
        let mut bars = Vec::new();
        let mut open: HashMap<(usize, i32), usize> = HashMap::new();
        let mut now = 0;
        for index in self.order() {
            let bar = &self.measures[index];
            bars.push((index, now));
            for (staff, voices) in bar.staves.iter().enumerate() {
                let mut items: Vec<&Item> = voices.iter().flatten().collect();
                items.sort_by_key(|item| item.start);
                for item in items {
                    let (start, long) = (now + item.start, item.length.ticks());
                    for tone in &item.notes {
                        let key = (staff, tone.midi());
                        let before = open.remove(&key).filter(|before| {
                            let sound = sounds[*before];
                            tone.tie_back && sound.start + sound.long == start
                        });
                        let own = before.unwrap_or_else(|| {
                            sounds.push(Sound {
                                start,
                                long: 0,
                                key: key.1,
                                staff,
                                bar: index,
                                at: tone.at,
                            });
                            sounds.len() - 1
                        });
                        sounds[own].long += long;
                        if tone.tie_on {
                            open.insert(key, own);
                        }
                    }
                }
            }
            now += bar.lasts();
        }
        sounds.sort_by_key(|sound| (sound.start, sound.staff, sound.key));
        (sounds, bars)
    }

    /// Notes that are written, without the short ones that take no time.
    pub fn notes(&self) -> usize {
        let items = self.measures.iter().flat_map(|bar| &bar.staves);
        let items = items.flatten().flatten();
        items.map(|item| item.notes.len()).sum()
    }
}

/// The largest number of ticks that divides all times of the score.
pub(crate) fn common(score: &Score) -> i64 {
    fn divisor(a: i64, b: i64) -> i64 {
        if b == 0 {
            a
        } else {
            divisor(b, a % b)
        }
    }
    let mut own = QUARTER;
    for bar in &score.measures {
        own = divisor(own, bar.expected());
        own = divisor(own, bar.length);
        for item in bar.staves.iter().flatten().flatten() {
            own = divisor(divisor(own, item.start), item.length.ticks());
        }
        for (start, _) in bar.clefs.iter().flatten() {
            own = divisor(own, *start);
        }
    }
    own.max(1)
}
