//! Shows text on a braille display and lets the reader move through it with the keys of the display.
//!
//! It opens only the one display that the owner approved. The HID library reads the names of the
//! attached devices before that, without opening them, and the pack does not use or report them.

pub mod cell;
pub mod device;
pub mod korean;
pub mod latin;
pub mod layout;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use lattice_pack_sdk::{
    input, EffectRequest, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::cell::{shown, Braille, Cell};
use crate::device::{check_path, Device, Devices, SystemDevices};
use crate::layout::{Key, Layout};

const LOOK: Duration = Duration::from_millis(20);

/// The pack. `D` is how displays are opened, which tests replace.
#[derive(Debug, Default)]
pub struct BrailleAdapter<D: Devices = SystemDevices> {
    devices: D,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Code {
    #[default]
    Auto,
    Korean,
    English,
}

#[derive(Deserialize)]
struct TranslateInput {
    text: String,
    #[serde(default)]
    code: Code,
    #[serde(default = "usual_width")]
    width: usize,
}

fn usual_width() -> usize {
    32
}

#[derive(Deserialize)]
struct ReadInput {
    device: String,
    text: String,
    #[serde(default)]
    code: Code,
    /// Character of the text to begin with.
    #[serde(default)]
    start: usize,
    #[serde(default = "usual_time")]
    seconds: u64,
}

fn usual_time() -> u64 {
    600
}

#[derive(Serialize)]
struct Line {
    braille: String,
    /// First character of the text in this line.
    from: usize,
}

#[derive(Serialize)]
struct Translated {
    lines: Vec<Line>,
    unknown: Vec<char>,
}

#[derive(Serialize)]
struct Read {
    cells: usize,
    rows: usize,
    /// First character that was shown last.
    position: usize,
    /// The reader went on after the last line.
    finished: bool,
    unknown: Vec<char>,
    /// Longest time from a key to the new cells.
    slowest_ms: f64,
}

fn translate(text: &str, code: Code) -> Braille {
    let (letters, places) = korean::joined(text);
    let hangul = |letter: &char| matches!(u32::from(*letter), 0x3131..=0x318e | 0xac00..=0xd7a3);
    let korean = match code {
        Code::Auto => letters.iter().any(hangul),
        Code::Korean => true,
        Code::English => false,
    };
    let mut braille = if korean {
        korean::translate(&letters)
    } else {
        latin::translate(&letters)
    };
    for from in &mut braille.from {
        *from = places[*from];
    }
    braille
}

/// A text on a display.
struct Reader<'a> {
    device: &'a mut dyn Device,
    layout: Layout,
    braille: Braille,
    lines: Vec<(usize, usize)>,
    line: usize,
}

impl Reader<'_> {
    fn show(&mut self) -> PackResult<()> {
        let lines: Vec<&[Cell]> = self
            .lines
            .iter()
            .skip(self.line)
            .take(self.layout.height())
            .map(|(start, end)| &self.braille.cells[*start..*end])
            .collect();
        for report in self.layout.write(&lines) {
            self.device.write(&report)?;
        }
        Ok(())
    }

    /// The character of the text under a cell of the display.
    fn under(&self, cell: usize) -> Option<usize> {
        let line = self.line + cell / self.layout.width();
        let (start, end) = *self.lines.get(line)?;
        let place = start + cell % self.layout.width();
        (place < end).then(|| self.braille.from[place])
    }

    fn position(&self) -> usize {
        let line = self.lines.get(self.line);
        line.map_or(0, |(start, _)| self.braille.from[*start])
    }

    /// Follows the keys until the time is over or the reader goes past the end.
    fn follow(&mut self, host: &dyn Host, until: Instant) -> PackResult<(bool, Duration)> {
        let mut down = BTreeSet::new();
        let mut slowest = Duration::ZERO;
        loop {
            if host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok((false, slowest));
            }
            let report = self
                .device
                .read(left.min(LOOK).max(Duration::from_millis(1)))?;
            let began = Instant::now();
            if report.is_empty() {
                continue;
            }
            let before = self.line;
            let mut others = Vec::new();
            for key in self.layout.pressed(&report, &mut down) {
                let page = self.layout.height();
                match key {
                    Key::Back => self.line = self.line.saturating_sub(page),
                    Key::First => self.line = 0,
                    Key::Forward if self.line + page >= self.lines.len() => {
                        return Ok((true, slowest));
                    }
                    Key::Forward => self.line += page,
                    Key::Cell(cell) => {
                        others.push(
                            json!({"key": "cell", "cell": cell, "character": self.under(cell)}),
                        );
                    }
                    Key::Other(number) => others.push(json!({"key": "other", "number": number})),
                }
            }
            if self.line != before {
                self.show()?;
                slowest = slowest.max(began.elapsed());
                host.emit("moved", &json!({"character": self.position()}))?;
            }
            for other in others {
                host.emit("key", &other)?;
            }
        }
    }
}

impl<D: Devices> BrailleAdapter<D> {
    fn read(&self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let input: ReadInput = input(request)?;
        check_path(&input.device)?;
        let braille = translate(&input.text, input.code);
        let minutes = input.seconds.div_ceil(60);
        let summary = if request.locale.starts_with("ko") {
            format!(
                "점자 디스플레이 {}에 글을 보여 주고 키 입력을 받습니다. 최대 {minutes}분.",
                input.device
            )
        } else {
            format!(
                "Show text on the braille display {} and take its keys, for at most {minutes} min.",
                input.device
            )
        };
        let grant = host.authorize(&EffectRequest {
            kind: "device.open".into(),
            summary,
            payload: json!({"device": "hid-braille", "path": input.device, "text": input.text, "seconds": input.seconds}),
        })?;
        if grant.id.is_empty() {
            return Err(PackError::denied("the approval is not valid"));
        }
        let until = Instant::now() + Duration::from_secs(input.seconds);
        let mut device = self.devices.open(&input.device)?;
        let layout = Layout::read(&device.descriptor()?)?;
        let lines = braille.lines(layout.width());
        let line = lines
            .iter()
            .rposition(|(start, _)| braille.from[*start] <= input.start)
            .unwrap_or(0);
        let mut reader = Reader {
            device: device.as_mut(),
            layout,
            braille,
            lines,
            line,
        };
        reader.show()?;
        let ended = reader.follow(host, until);
        let blank = reader.layout.write(&[]);
        let cleared = blank
            .iter()
            .try_for_each(|report| reader.device.write(report));
        let (finished, slowest) = ended?;
        cleared?;
        Outcome::of(&Read {
            cells: reader.layout.width(),
            rows: reader.layout.height(),
            position: reader.position(),
            finished,
            slowest_ms: slowest.as_secs_f64() * 1_000.0,
            unknown: reader.braille.unknown,
        })
    }
}

impl<D: Devices + Default> Pack for BrailleAdapter<D> {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "translate" => {
                let input: TranslateInput = input(request)?;
                let braille = translate(&input.text, input.code);
                let lines = braille
                    .lines(input.width)
                    .into_iter()
                    .map(|(start, end)| Line {
                        braille: shown(&braille.cells[start..end]),
                        from: braille.from[start],
                    });
                Outcome::of(&Translated {
                    lines: lines.collect(),
                    unknown: braille.unknown.clone(),
                })
            }
            "read" => self.read(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
