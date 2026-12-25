//! Whether guesses in a tree are worth it: the same answers made in three ways, and what each
//! of them took.

use std::path::Path;
use std::time::Instant;

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use serde::{Deserialize, Serialize};
use small_model::model::line;
use small_model::{Cache, Model};

use crate::draft::{answer, Shape, Told};

/// The tree has to be this much faster than a line of guesses.
pub const FASTER: f64 = 1.2;
/// On the battery an answer has to take this much less energy than without guesses.
pub const SAVING: f64 = 1.10;
const WORDS: usize = 8;
const ROUNDS: usize = 6;

/// A counter of energy, where the computer lets a program read one.
#[derive(Debug, Clone, Copy)]
pub struct Meter;

const COUNTER: &str = "/sys/class/powercap/intel-rapl:0/energy_uj";
const HIGHEST: &str = "/sys/class/powercap/intel-rapl:0/max_energy_range_uj";

impl Meter {
    fn read(file: &str) -> Option<f64> {
        let text = std::fs::read_to_string(Path::new(file)).ok()?;
        Some(text.trim().parse::<f64>().ok()? / 1e6)
    }

    pub fn joules(self) -> Option<f64> {
        Self::read(COUNTER)
    }

    pub fn since(self, before: Option<f64>) -> Option<f64> {
        let (before, now) = (before?, self.joules()?);
        if now >= before {
            Some(now - before)
        } else {
            Some(now + Self::read(HIGHEST)? - before)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Way {
    pub words: usize,
    pub seconds: f64,
    pub words_per_second: f64,
    pub joules_per_word: Option<f64>,
    /// Words of the answer for each call of the large model.
    pub words_per_call: f64,
    /// Part of the guesses that was right.
    pub right: f64,
    #[serde(skip)]
    joules: Option<f64>,
    #[serde(skip)]
    calls: usize,
    #[serde(skip)]
    guessed: usize,
    #[serde(skip)]
    hits: usize,
}

impl Way {
    fn add(&mut self, told: &Told, seconds: f64, joules: Option<f64>) {
        self.joules = match (self.words, self.joules) {
            (0, _) => joules,
            (_, before) => before.zip(joules).map(|(a, b)| a + b),
        };
        self.words += told.words.len();
        self.seconds += seconds;
        self.calls += told.calls + 1;
        self.guessed += told.guessed;
        self.hits += told.right;
        let words = self.words.max(1) as f64;
        self.words_per_second = words / self.seconds.max(1e-9);
        self.joules_per_word = self.joules.map(|joules| joules / words);
        self.words_per_call = words / self.calls as f64;
        self.right = self.hits as f64 / self.guessed.max(1) as f64;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub plain: Way,
    pub line: Way,
    pub tree: Way,
    /// The least likely guess that was still tried.
    pub floor: f32,
    /// All three ways gave the same answers.
    pub same: bool,
    pub tree_over_line: f64,
    pub tree_over_plain: f64,
    pub energy_gain: Option<f64>,
    /// Whether the tree is fast enough to stay in the application.
    pub reached: bool,
}

impl Trial {
    /// The way for an answer now. On the battery only a measured saving counts.
    pub fn best(trial: Option<&Trial>, mains: bool) -> Kind {
        let Some(trial) = trial else {
            return if mains { Kind::Tree } else { Kind::Plain };
        };
        if !mains {
            let saves = trial.energy_gain.is_some_and(|gain| gain >= SAVING);
            return if saves { Kind::Tree } else { Kind::Plain };
        }
        let (plain, line, tree) = (&trial.plain, &trial.line, &trial.tree);
        let speed = |way: &Way| way.words_per_second;
        if speed(plain) >= speed(line).max(speed(tree)) {
            Kind::Plain
        } else if speed(line) > speed(tree) {
            Kind::Line
        } else {
            Kind::Tree
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Plain,
    Line,
    Tree,
}

impl Kind {
    pub fn shape(self, tree: &Shape) -> Shape {
        match self {
            Self::Plain => Shape { nodes: 0, ..*tree },
            Self::Line => Shape {
                branches: 1,
                ..*tree
            },
            Self::Tree => *tree,
        }
    }
}

/// Seconds of one call with this many words after a text.
fn call(model: &Model, text: &[u32], words: usize) -> f64 {
    let mut cache = Cache::default();
    let all: Vec<usize> = (0..text.len()).collect();
    model.step(text, &line(0, text.len()), &mut cache);
    cache.keep(&all, model.config.head);
    let now = vec![text[0]; words];
    let steps = line(text.len(), words);
    let mut best = f64::MAX;
    for _ in 0..ROUNDS {
        let start = Instant::now();
        model.step(&now, &steps, &mut cache);
        best = best.min(start.elapsed().as_secs_f64());
        cache.keep(&[], model.config.head);
    }
    best
}

/// A guess saves a call of the large model when it is right, and costs a place in a call of both
/// models in any case. Below this likelihood the cost is higher.
pub fn floor(large: &Model, small: &Model, text: &[u32]) -> f32 {
    let single = call(large, text, 1);
    let more = (call(large, text, 1 + WORDS) - single) / WORDS as f64;
    let guess = call(small, text, 1);
    ((more + guess) / single).clamp(0.02, 0.95) as f32
}

/// Answers every question in all ways, in turn, so that nothing else on the computer favours one.
pub fn measure(
    host: &dyn Host,
    (large, small): (&Model, &Model),
    questions: &[Vec<u32>],
    most: usize,
    tree: &Shape,
) -> PackResult<Trial> {
    let kinds = [Kind::Plain, Kind::Line, Kind::Tree];
    let mut ways = [Way::default(), Way::default(), Way::default()];
    let mut same = true;
    for (at, question) in questions.iter().enumerate() {
        let mut answers: [Vec<u32>; 3] = Default::default();
        for turn in 0..3 {
            let which = (at + turn) % 3;
            let done = (at * 3 + turn) * 1000 / (questions.len() * 3);
            host.progress(done as u32, "answering in three ways");
            let shape = kinds[which].shape(tree);
            let (joules, start) = (Meter.joules(), Instant::now());
            let told = answer(large, small, question, most, &shape, || host.cancelled());
            let seconds = start.elapsed().as_secs_f64();
            ways[which].add(&told, seconds, Meter.since(joules));
            answers[which] = told.words;
            if host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
        }
        same &= answers[0] == answers[1] && answers[0] == answers[2];
    }
    let [plain, line, tree_way] = ways;
    let tree_over_line = tree_way.words_per_second / line.words_per_second;
    let gain = plain.joules_per_word.zip(tree_way.joules_per_word);
    Ok(Trial {
        tree_over_line,
        tree_over_plain: tree_way.words_per_second / plain.words_per_second,
        energy_gain: gain.map(|(plain, tree)| plain / tree),
        reached: same && tree_over_line >= FASTER,
        floor: tree.floor,
        same,
        plain,
        line,
        tree: tree_way,
    })
}
