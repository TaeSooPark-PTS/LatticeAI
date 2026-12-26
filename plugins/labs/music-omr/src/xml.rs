//! Writes a score as MusicXML, which notation programs open.

use std::fmt::Write;

use crate::events::{Clef, Length, Stem, QUARTER};
use crate::piece::Line;
use crate::score::{common, Item, Measure, Score, Tone, Verdict};
use crate::signs::Kind;

const KINDS: [&str; 10] = [
    "breve", "whole", "half", "quarter", "eighth", "16th", "32nd", "64th", "128th", "256th",
];

fn clean(text: &str) -> String {
    let mut out = String::new();
    for letter in text.chars() {
        match letter {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ if letter.is_control() => out.push(' '),
            _ => out.push(letter),
        }
    }
    out
}

/// Staves that make one instrument: two whose bar lines run through, as for a piano.
fn parts(score: &Score) -> Vec<Vec<usize>> {
    let mut parts: Vec<Vec<usize>> = Vec::new();
    let mut run: Vec<usize> = Vec::new();
    for staff in 0..score.staves {
        run.push(staff);
        if score.joined.get(staff) == Some(&true) {
            continue;
        }
        let run = std::mem::take(&mut run);
        if run.len() == 2 {
            parts.push(run);
        } else {
            parts.extend(run.into_iter().map(|staff| vec![staff]));
        }
    }
    parts
}

/// How a note stands among others.
#[derive(Debug, Clone, Copy)]
struct Sort {
    /// Sounds with the note before it.
    chord: bool,
    /// Takes no time of its own.
    grace: bool,
    voice: usize,
    staff: Option<usize>,
    stem: Stem,
    /// Begins and ends a group.
    group: (bool, bool),
}

struct Writer {
    out: String,
    /// Ticks in one of the divisions of the file.
    step: i64,
}

/// Where the notes of a group begin and end.
#[derive(Default)]
struct Groups {
    now: Option<(u8, u8)>,
    filled: i64,
    shortest: i64,
}

impl Groups {
    /// Whether the group begins and whether it ends with this length.
    fn next(&mut self, length: Length) -> (bool, bool) {
        if length.group.is_none() || length.group != self.now {
            self.now = None;
        }
        let Some((many, _)) = length.group else {
            return (false, false);
        };
        let plain = Length {
            group: None,
            dots: 0,
            ..length
        };
        let own = Length {
            group: None,
            ..length
        };
        let begins = self.now.is_none();
        if begins {
            self.now = length.group;
            self.filled = 0;
            self.shortest = i64::MAX;
        }
        self.filled += own.ticks();
        self.shortest = self.shortest.min(plain.ticks());
        let ends = self.filled >= i64::from(many) * self.shortest;
        if ends {
            self.now = None;
        }
        (begins, ends)
    }
}

impl Writer {
    fn tag(&mut self, name: &str, value: impl std::fmt::Display) {
        let _ = write!(self.out, "<{name}>{value}</{name}>");
    }

    fn clef(&mut self, clef: Clef, number: Option<usize>) {
        let sign = match clef.kind {
            Kind::ClefF => "F",
            Kind::ClefC => "C",
            _ => "G",
        };
        match number {
            Some(number) => {
                let _ = write!(self.out, "<clef number=\"{number}\">");
            }
            None => self.out.push_str("<clef>"),
        }
        self.tag("sign", sign);
        self.tag("line", clef.step / 2 + 1);
        if clef.kind == Kind::ClefTenor {
            self.tag("clef-octave-change", -1);
        }
        self.out.push_str("</clef>");
    }

    fn attributes(&mut self, bar: &Measure, before: Option<&Measure>, part: &[usize]) {
        let held = |staff: &usize| bar.holding.get(*staff);
        let changed =
            |test: &dyn Fn(usize) -> bool| before.is_none() || part.iter().any(|own| test(*own));
        let key = changed(&|staff| {
            before
                .and_then(|before| before.holding.get(staff))
                .map(|own| own.key)
                != bar.holding.get(staff).map(|own| own.key)
        });
        let clefs = changed(&|staff| {
            let last = before.and_then(|before| {
                let later = before.clefs.get(staff).and_then(|clefs| clefs.last());
                let own = before.holding.get(staff).map(|own| own.clef);
                later.map(|(_, clef)| *clef).or(own)
            });
            last != bar.holding.get(staff).map(|own| own.clef)
        });
        let meter = before.is_none_or(|before| before.meter != bar.meter);
        if !(key || clefs || meter) {
            return;
        }
        self.out.push_str("<attributes>");
        if before.is_none() {
            let divisions = QUARTER / self.step;
            self.tag("divisions", divisions);
        }
        if let (true, Some(own)) = (key, part.first().and_then(held)) {
            let _ = write!(self.out, "<key><fifths>{}</fifths></key>", own.key);
        }
        if let (true, Some(own)) = (meter, bar.meter) {
            let _ = write!(
                self.out,
                "<time><beats>{}</beats><beat-type>{}</beat-type></time>",
                own.beats, own.unit
            );
        }
        if before.is_none() && part.len() > 1 {
            self.tag("staves", part.len());
        }
        if clefs {
            for (number, own) in part.iter().enumerate() {
                if let Some(own) = held(own) {
                    self.clef(own.clef, (part.len() > 1).then_some(number + 1));
                }
            }
        }
        self.out.push_str("</attributes>");
    }

    fn shift(&mut self, name: &str, ticks: i64) {
        if ticks > 0 {
            let _ = write!(
                self.out,
                "<{name}><duration>{}</duration></{name}>",
                ticks / self.step
            );
        }
    }

    fn note(&mut self, tone: Option<&Tone>, length: Length, sort: Sort) {
        let Sort {
            chord,
            grace,
            voice,
            staff,
            stem,
            group,
        } = sort;
        self.out.push_str("<note>");
        if grace {
            self.out.push_str("<grace/>");
        }
        if chord {
            self.out.push_str("<chord/>");
        }
        match tone {
            Some(tone) => {
                self.out.push_str("<pitch>");
                let letters = ["C", "D", "E", "F", "G", "A", "B"];
                self.tag("step", letters[tone.pitch.rem_euclid(7) as usize]);
                if tone.alter != 0 {
                    self.tag("alter", tone.alter);
                }
                self.tag("octave", tone.pitch.div_euclid(7).clamp(0, 9));
                self.out.push_str("</pitch>");
            }
            None => self.out.push_str("<rest/>"),
        }
        if !grace {
            self.tag("duration", length.ticks() / self.step);
        }
        let ties = tone.map_or((false, false), |own| (own.tie_back, own.tie_on));
        for (on, kind) in [(ties.0, "stop"), (ties.1, "start")] {
            if on {
                let _ = write!(self.out, "<tie type=\"{kind}\"/>");
            }
        }
        self.tag("voice", voice);
        self.tag("type", KINDS[(length.level + 1).clamp(0, 9) as usize]);
        for _ in 0..length.dots {
            self.out.push_str("<dot/>");
        }
        if let Some(sign) = tone.and_then(|own| own.sign) {
            let name = match sign {
                2 => "double-sharp",
                1 => "sharp",
                -1 => "flat",
                -2 => "flat-flat",
                _ => "natural",
            };
            self.tag("accidental", name);
        }
        if let Some((many, time)) = length.group {
            let _ = write!(
                self.out,
                "<time-modification><actual-notes>{many}</actual-notes><normal-notes>{time}</normal-notes></time-modification>"
            );
        }
        match (tone, stem) {
            (Some(_), Stem::Up) => self.tag("stem", "up"),
            (Some(_), Stem::Down) => self.tag("stem", "down"),
            _ => {}
        }
        if let Some(staff) = staff {
            self.tag("staff", staff);
        }
        let marks = [
            (ties.0, "<tied type=\"stop\"/>"),
            (ties.1, "<tied type=\"start\"/>"),
            (group.0 && !chord, "<tuplet type=\"start\"/>"),
            (group.1 && !chord, "<tuplet type=\"stop\"/>"),
        ];
        if marks.iter().any(|(on, _)| *on) {
            self.out.push_str("<notations>");
            for (_, mark) in marks.iter().filter(|(on, _)| *on) {
                self.out.push_str(mark);
            }
            self.out.push_str("</notations>");
        }
        self.out.push_str("</note>");
    }

    fn item(&mut self, item: &Item, voice: usize, staff: Option<usize>, groups: &mut Groups) {
        let sort = Sort {
            chord: false,
            grace: false,
            voice,
            staff,
            stem: Stem::None,
            group: (false, false),
        };
        for (length, notes) in &item.graces {
            for (index, tone) in notes.iter().enumerate() {
                let chord = index > 0;
                self.note(
                    Some(tone),
                    *length,
                    Sort {
                        chord,
                        grace: true,
                        ..sort
                    },
                );
            }
        }
        let group = groups.next(item.length);
        let sort = Sort { group, ..sort };
        if item.notes.is_empty() {
            self.note(None, item.length, sort);
        }
        for (index, tone) in item.notes.iter().enumerate() {
            let (chord, stem) = (index > 0, item.stem);
            self.note(
                Some(tone),
                item.length,
                Sort {
                    chord,
                    stem,
                    ..sort
                },
            );
        }
    }

    fn line(&mut self, line: Line, left: bool) {
        let repeat = if left { line.forward } else { line.back };
        let style = match (left, line) {
            (false, _) if line.back || (line.heavy && !line.forward) => "light-heavy",
            (false, _) if line.double && !line.forward => "light-light",
            (true, _) if line.forward => "heavy-light",
            _ => return,
        };
        let side = if left { "left" } else { "right" };
        let _ = write!(
            self.out,
            "<barline location=\"{side}\"><bar-style>{style}</bar-style>"
        );
        if repeat {
            let way = if left { "forward" } else { "backward" };
            let _ = write!(self.out, "<repeat direction=\"{way}\"/>");
        }
        self.out.push_str("</barline>");
    }

    fn staff(&mut self, bar: &Measure, staff: usize, first: usize, number: Option<usize>) {
        let mut clefs = bar.clefs.get(staff).into_iter().flatten().peekable();
        let voices = bar.staves.get(staff).map_or(&[][..], Vec::as_slice);
        if voices.is_empty() {
            let _ = write!(
                self.out,
                "<note><rest measure=\"yes\"/><duration>{}</duration><voice>{first}</voice>",
                bar.lasts() / self.step
            );
            if let Some(number) = number {
                self.tag("staff", number);
            }
            self.out.push_str("</note>");
        }
        for (index, voice) in voices.iter().enumerate() {
            let mut now = 0;
            let mut groups = Groups::default();
            for item in voice {
                if item.start < now {
                    self.shift("backup", now - item.start);
                } else {
                    self.shift("forward", item.start - now);
                }
                while let Some((_, clef)) =
                    clefs.next_if(|(start, _)| index == 0 && *start <= item.start)
                {
                    self.out.push_str("<attributes>");
                    self.clef(*clef, number);
                    self.out.push_str("</attributes>");
                }
                self.item(item, first + index, number, &mut groups);
                now = item.start + item.length.ticks();
            }
            if index + 1 == voices.len() {
                self.shift("forward", bar.lasts() - now);
            } else {
                self.shift("backup", now);
            }
        }
        for (_, clef) in clefs {
            self.out.push_str("<attributes>");
            self.clef(*clef, number);
            self.out.push_str("</attributes>");
        }
    }
}

/// Writes the whole score.
pub fn write(score: &Score, verdicts: &[Verdict], title: &str) -> String {
    let parts = parts(score);
    let step = common(score);
    let step = if QUARTER / step > 16_383 { 2 } else { step };
    let mut writer = Writer {
        out: String::new(),
        step,
    };
    writer.out.push_str(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 4.0 Partwise//EN\" \"http://www.musicxml.org/dtds/partwise.dtd\">\n<score-partwise version=\"4.0\"><work>",
    );
    writer.tag("work-title", clean(title));
    writer.out.push_str("</work><part-list>");
    for (index, _) in parts.iter().enumerate() {
        let number = index + 1;
        let _ = write!(
            writer.out,
            "<score-part id=\"P{number}\"><part-name>{number}</part-name></score-part>"
        );
    }
    writer.out.push_str("</part-list>\n");
    for (index, part) in parts.iter().enumerate() {
        let _ = writeln!(writer.out, "<part id=\"P{}\">", index + 1);
        let mut before: Option<&Measure> = None;
        for (place, (bar, verdict)) in score.measures.iter().zip(verdicts).enumerate() {
            let second = place > 0 && verdict.number == verdicts[place - 1].number;
            let _ = write!(writer.out, "<measure number=\"{}", verdict.number);
            if second {
                writer.out.push_str("X1");
            }
            writer.out.push('"');
            if verdict.part && (second || verdict.number == 0) {
                writer.out.push_str(" implicit=\"yes\"");
            }
            writer.out.push('>');
            if bar.starts_line && place > 0 {
                writer.out.push_str("<print new-system=\"yes\"/>");
            }
            let opens = place > 0 && score.measures[place - 1].after.forward;
            let mut left = bar.before;
            left.forward |= opens;
            writer.line(left, true);
            writer.attributes(bar, before, part);
            for (number, staff) in part.iter().enumerate() {
                if number > 0 {
                    writer.shift("backup", bar.lasts());
                }
                let own = (part.len() > 1).then_some(number + 1);
                writer.staff(bar, *staff, number * 4 + 1, own);
            }
            writer.line(bar.after, false);
            writer.out.push_str("</measure>\n");
            before = Some(bar);
        }
        writer.out.push_str("</part>\n");
    }
    writer.out.push_str("</score-partwise>\n");
    writer.out
}
