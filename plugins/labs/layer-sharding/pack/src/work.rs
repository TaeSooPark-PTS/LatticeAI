//! The work of both computers: the one that asks and the one that helps.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde::{Deserialize, Serialize};
use small_model::base::Files;
use small_model::config::Config;
use small_model::model::line as steps;
use small_model::talk::Pick;
use small_model::{Cache, Model};

use crate::line::{Line, Side, Wire};
use crate::split::{Costs, Cut, WINDOW, WORTH};

/// Words of a question that go over the line at once.
const PIECE: usize = 32;
const FORM: u32 = 1;
/// Memory for the weights, beside the rest of the work.
const ROOM: usize = 6 << 30;
/// Words before the one that a layer is measured with.
const BEFORE: usize = 32;
const MEASURED: Duration = Duration::from_millis(200);
const TRIPS: usize = 8;
const MOST_TEXTS: usize = 256;
const LOADING: Duration = Duration::from_mins(10);
const SILENCE: Duration = Duration::from_mins(1);

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Said {
    /// What the asking computer has. The other one measures its layer.
    Have {
        form: u32,
        sha256: String,
    },
    /// Seconds for one word through one layer, and how many layers fit.
    Can {
        layer: f64,
        most: usize,
    },
    /// The numbers come back as they are, to measure the way.
    Echo,
    /// Hold the layers from this one on.
    Hold {
        from: usize,
    },
    Held,
    /// Words of a text, from a place in it. `row` asks for the last one back.
    Run {
        text: usize,
        row: bool,
    },
    Ran {
        text: usize,
    },
    Forget {
        text: usize,
    },
    Failed {
        why: String,
    },
    End,
}

/// A message: how long its first part is, that part as JSON, and numbers.
fn pack(said: &Said, numbers: &[f32]) -> PackResult<Vec<u8>> {
    let head = serde_json::to_vec(said)?;
    let mut message = Vec::with_capacity(4 + head.len() + numbers.len() * 4);
    let long = u32::try_from(head.len()).map_err(|error| PackError::internal(error.to_string()))?;
    message.extend(long.to_le_bytes());
    message.extend(head);
    message.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
    Ok(message)
}

fn unpack(message: &[u8]) -> Option<(Said, Vec<f32>)> {
    let (long, rest) = message.split_first_chunk::<4>()?;
    let (head, numbers) = rest.split_at_checked(u32::from_le_bytes(*long) as usize)?;
    let (numbers, left) = numbers.as_chunks::<4>();
    let numbers = numbers.iter().map(|part| f32::from_le_bytes(*part));
    left.is_empty()
        .then(|| Some((serde_json::from_slice(head).ok()?, numbers.collect())))?
}

fn strange() -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        "the other computer said something unexpected",
    )
}

impl<W: Wire> Line<'_, W> {
    fn say(&mut self, said: &Said, numbers: &[f32]) -> PackResult<()> {
        self.send(&pack(said, numbers)?)
    }

    fn hear(&mut self) -> PackResult<(Said, Vec<f32>)> {
        match unpack(&self.receive()?).ok_or_else(strange)? {
            (Said::Failed { why }, _) => {
                let text = format!("the other computer stopped: {why}");
                Err(PackError::new(ErrorCode::Unavailable, text))
            }
            heard => Ok(heard),
        }
    }
}

fn layer_bytes(config: &Config) -> usize {
    let tables = config.vocab * config.width * (2 - usize::from(config.tied));
    (config.numbers() - tables) / config.layers.max(1) * 4
}

fn fitting(config: &Config, ends: bool, room: usize) -> usize {
    let tables = config.vocab * config.width * (2 - usize::from(config.tied)) * 4;
    let left = room.saturating_sub(if ends { tables } else { 0 });
    (left / layer_bytes(config).max(1)).min(config.layers)
}

fn timed(mut work: impl FnMut()) -> f64 {
    let start = Instant::now();
    let mut count = 0_u32;
    while start.elapsed() < MEASURED {
        work();
        count += 1;
    }
    start.elapsed().as_secs_f64() / f64::from(count.max(1))
}

/// Seconds for one word through one layer.
fn layer_cost(files: &Files) -> PackResult<f64> {
    let model = Model::part(files.config.clone(), files, 0..1, false)?;
    let (width, head) = (model.config.width, model.config.head);
    let mut cache = Cache::default();
    let before: Vec<usize> = (0..BEFORE).collect();
    model.run(
        0..1,
        vec![0.1; BEFORE * width],
        &steps(0, BEFORE),
        &mut cache,
    );
    cache.keep(&before, head);
    Ok(timed(|| {
        model.run(0..1, vec![0.1; width], &steps(BEFORE, 1), &mut cache);
        cache.shorten(BEFORE, head);
    }))
}

/// Words in, some layers, and what the cache keeps.
fn through(model: &Model, layers: Range<usize>, x: Vec<f32>, cache: &mut Cache) -> Vec<f32> {
    let count = x.len() / model.config.width;
    let x = model.run(layers, x, &steps(cache.len(), count), cache);
    let all: Vec<usize> = (0..count).collect();
    cache.keep(&all, model.config.head);
    x
}

/// What a computer that helped has done.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Helped {
    pub visits: usize,
    pub words: usize,
    /// The first of the layers that it held last.
    pub from: Option<usize>,
}

fn visit<W: Wire>(files: &Files, line: &mut Line<W>, helped: &mut Helped) -> PackResult<()> {
    let config = &files.config;
    let mut held: Option<(usize, Model)> = None;
    let mut texts: BTreeMap<usize, Cache> = BTreeMap::new();
    loop {
        let (said, x) = line.hear()?;
        match said {
            Said::Have { form, sha256 } => {
                if form != FORM {
                    let text = "the other computer has another version of this pack";
                    return Err(PackError::new(ErrorCode::Conflict, text));
                }
                if sha256 != files.sha256 {
                    let text = "the two computers were given different models";
                    return Err(PackError::new(ErrorCode::Conflict, text));
                }
                let layer = layer_cost(files)?;
                let most = fitting(config, false, ROOM);
                line.say(&Said::Can { layer, most }, &[])?;
            }
            Said::Echo => line.say(&Said::Echo, &x)?,
            Said::Hold { from } => {
                if from >= config.layers || config.layers - from > fitting(config, false, ROOM) {
                    return Err(PackError::invalid("these layers do not fit here"));
                }
                let layers = from..config.layers;
                held = Some((from, Model::part(config.clone(), files, layers, false)?));
                helped.from = Some(from);
                texts.clear();
                line.say(&Said::Held, &[])?;
            }
            Said::Run { text, row } => {
                let (from, model) = held.as_ref().ok_or_else(strange)?;
                let full = x.is_empty() || x.len() % config.width != 0;
                if full || (!texts.contains_key(&text) && texts.len() >= MOST_TEXTS) {
                    return Err(strange());
                }
                helped.words += x.len() / config.width;
                let cache = texts.entry(text).or_default();
                let x = through(model, *from..config.layers, x, cache);
                let last = if row { x.len() - config.width } else { x.len() };
                line.say(&Said::Ran { text }, &x[last..])?;
            }
            Said::Forget { text } => {
                texts.remove(&text);
            }
            Said::End => return Ok(()),
            _ => return Err(strange()),
        }
    }
}

/// Helps one computer after another until none came for `idle`, or the owner stops it.
pub fn help<W: Wire>(files: &Files, wire: &W, secret: &[u8], idle: Duration) -> PackResult<Helped> {
    let mut helped = Helped::default();
    loop {
        let mut line = match Line::meet(wire, secret, Side::Help, idle, LOADING) {
            Ok(line) => line,
            Err(error)
                if matches!(error.code, ErrorCode::TimedOut | ErrorCode::Cancelled)
                    && helped.visits > 0 =>
            {
                return Ok(helped)
            }
            Err(error) => return Err(error),
        };
        helped.visits += 1;
        if let Err(error) = visit(files, &mut line, &mut helped) {
            if error.code == ErrorCode::Cancelled {
                return Ok(helped);
            }
            let why = error.message;
            if line.say(&Said::Failed { why }, &[]).is_err() {
                return Ok(helped);
            }
        }
    }
}

struct Text {
    words: Vec<u32>,
    read: usize,
    answer: Vec<u32>,
    cache: Cache,
}

impl Text {
    fn take(&mut self) -> &[u32] {
        let start = self.read;
        self.read = self.words.len().min(start + PIECE);
        &self.words[start..self.read]
    }

    fn done(&self, most: usize, ends: &[u32]) -> bool {
        let last = self.answer.last();
        self.answer.len() >= most || last.is_some_and(|last| ends.contains(last))
    }
}

fn texts(asked: &[Vec<u32>]) -> Vec<Text> {
    let text = |words: &Vec<u32>| Text {
        words: words.clone(),
        read: 0,
        answer: Vec::new(),
        cache: Cache::default(),
    };
    asked.iter().map(text).collect()
}

/// What came out, and in how many seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub answers: Vec<Vec<u32>>,
    pub words: usize,
    pub seconds: f64,
}

fn told(texts: Vec<Text>, start: Instant) -> Told {
    Told {
        words: texts.iter().map(|text| text.read).sum(),
        seconds: start.elapsed().as_secs_f64(),
        answers: texts.into_iter().map(|text| text.answer).collect(),
    }
}

/// This computer with all layers.
pub fn alone(
    files: &Files,
    asked: &[Vec<u32>],
    most: usize,
    stopped: impl Fn() -> bool,
) -> PackResult<Told> {
    let model = Model::read(files.config.clone(), files)?;
    let start = Instant::now();
    let mut texts = texts(asked);
    for text in &mut texts {
        while text.read < text.words.len() {
            if stopped() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            let x = model.enter(text.take());
            let x = through(&model, 0..model.layers.len(), x, &mut text.cache);
            if text.read == text.words.len() {
                let scores = model.leave(&x[x.len() - model.config.width..]);
                let next = Pick::Best.choose(&scores);
                text.answer.push(next);
                if !text.done(most, &files.ends) {
                    text.words.push(next);
                }
            }
        }
    }
    Ok(told(texts, start))
}

/// This computer with the first layers and another one with the rest.
pub struct Pair<'a, 'b, W> {
    files: &'a Files<'a>,
    line: Line<'b, W>,
    pub costs: Costs,
}

impl<W> std::fmt::Debug for Pair<'_, '_, W> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Pair")
            .field("costs", &self.costs)
            .finish_non_exhaustive()
    }
}

impl<'a, 'b, W: Wire> Pair<'a, 'b, W> {
    /// Meets the other computer and measures both, and the way between them.
    pub fn meet(files: &'a Files<'a>, wire: &'b W, secret: &'b [u8]) -> PackResult<Self> {
        let config = &files.config;
        let mut line = Line::meet(wire, secret, Side::Lead, SILENCE, SILENCE)?;
        let sha256 = files.sha256.clone();
        line.say(&Said::Have { form: FORM, sha256 }, &[])?;
        let (Said::Can { layer, most }, _) = line.hear()? else {
            return Err(strange());
        };
        let own_layer = layer_cost(files)?;
        let row = vec![0.1; config.width];
        let mut trips = Vec::with_capacity(TRIPS);
        for _ in 0..TRIPS {
            let start = Instant::now();
            line.say(&Said::Echo, &row)?;
            let (Said::Echo, back) = line.hear()? else {
                return Err(strange());
            };
            if back != row {
                return Err(strange());
            }
            trips.push(start.elapsed().as_secs_f64());
        }
        trips.sort_by(f64::total_cmp);
        let tables = Model::part(config.clone(), files, 0..0, true)?;
        let ends = timed(|| drop(tables.leave(&tables.enter(&[0]))));
        let costs = Costs {
            layers: config.layers,
            own_layer,
            other_layer: layer.max(1e-9),
            ends,
            trip: trips[TRIPS / 2],
            own_most: fitting(config, true, ROOM),
            other_most: most,
        };
        Ok(Self { files, line, costs })
    }

    /// The cut that is worth it: faster by enough, or the only way to run this model.
    pub fn worth(&self, texts: usize) -> Option<Cut> {
        let cut = self.costs.best(texts)?;
        self.costs
            .gain(&cut)
            .is_none_or(|gain| gain >= WORTH)
            .then_some(cut)
    }

    /// Answers with both computers. Every answer is the one that a single computer gives.
    pub fn answer(&mut self, own: usize, asked: &[Vec<u32>], most: usize) -> PackResult<Told> {
        let config = &self.files.config;
        self.line.silence = LOADING;
        self.line.say(&Said::Hold { from: own }, &[])?;
        let model = Model::part(config.clone(), self.files, 0..own, true)?;
        let (Said::Held, _) = self.line.hear()? else {
            return Err(strange());
        };
        self.line.silence = SILENCE;
        let start = Instant::now();
        let mut texts = texts(asked);
        let mut ready: VecDeque<usize> = (0..texts.len()).collect();
        let mut away = 0;
        while !ready.is_empty() || away > 0 {
            if away < WINDOW {
                if let Some(at) = ready.pop_front() {
                    let text = &mut texts[at];
                    let x = through(&model, 0..own, model.enter(text.take()), &mut text.cache);
                    let row = text.read == text.words.len();
                    self.line.say(&Said::Run { text: at, row }, &x)?;
                    away += 1;
                    if !row {
                        ready.push_front(at);
                    }
                    continue;
                }
            }
            let (Said::Ran { text: at }, x) = self.line.hear()? else {
                return Err(strange());
            };
            away -= 1;
            if x.is_empty() {
                continue;
            }
            let text = texts.get_mut(at).filter(|_| x.len() == config.width);
            let text = text.ok_or_else(strange)?;
            let next = Pick::Best.choose(&model.leave(&x));
            text.answer.push(next);
            if text.done(most, &self.files.ends) {
                self.line.say(&Said::Forget { text: at }, &[])?;
            } else {
                text.words.push(next);
                ready.push_back(at);
            }
        }
        Ok(told(texts, start))
    }

    pub fn end(mut self) -> PackResult<()> {
        self.line.say(&Said::End, &[])
    }
}
