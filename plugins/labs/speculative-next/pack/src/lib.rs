//! Faster answers of a language model: a small model guesses several ways at once, and the large
//! one checks them all in one call. Measures whether that is worth it on this computer.

pub mod draft;
pub mod trial;

use lattice_pack_sdk::{
    input, read_all, Bytes, Host, Outcome, Pack, PackError, PackResult, Request, StoreOp,
};
use serde::Deserialize;
use serde_json::json;
use small_model::base::{base, Base};

use crate::draft::{answer, Draft, Shape};
use crate::trial::{floors, measure, Floors, Trial};

const MOST_TEXT: u64 = 4 << 20;
/// Words of a question that the costs are measured with.
const SHORT: usize = 256;

/// The pack.
#[derive(Debug, Default)]
pub struct SpeculativeNext;

#[derive(Deserialize)]
struct Guesses {
    #[serde(default = "branches")]
    branches: usize,
    #[serde(default = "depth")]
    depth: usize,
    #[serde(default = "nodes")]
    nodes: usize,
}

impl Default for Guesses {
    fn default() -> Self {
        Self {
            branches: branches(),
            depth: depth(),
            nodes: nodes(),
        }
    }
}

fn branches() -> usize {
    3
}

fn depth() -> usize {
    8
}

fn nodes() -> usize {
    16
}

fn most() -> usize {
    128
}

#[derive(Deserialize)]
struct Try {
    #[serde(default = "most")]
    most: usize,
    #[serde(default)]
    tree: Guesses,
}

#[derive(Deserialize)]
struct Ask {
    prompt: String,
    #[serde(default = "most")]
    most: usize,
    #[serde(default)]
    tree: Guesses,
}

#[derive(Deserialize)]
struct Question {
    prompt: String,
}

/// Both models, and the name of what was measured with them.
struct Pair {
    large: Base,
    small: Draft,
    key: String,
}

fn pair(host: &dyn Host, request: &Request) -> PackResult<Pair> {
    let large = base(host, request, "model")?;
    let small = base(host, request, "draft")?;
    let text = "the small model has other words than the large one";
    if large.model.config.vocab != small.model.config.vocab
        || large.words.numbers("Two words. 둘")? != small.words.numbers("Two words. 둘")?
    {
        return Err(PackError::invalid(text).at("/inputs/draft"));
    }
    let key = format!("pair/{}/{}", large.sha256, small.sha256);
    let small =
        Draft::among(small.model, small.offers).map_err(|error| error.at("/inputs/draft"))?;
    Ok(Pair { large, small, key })
}

fn shape(guesses: &Guesses, floors: &Floors) -> Shape {
    Shape {
        branches: guesses.branches,
        depth: guesses.depth,
        nodes: guesses.nodes,
        floor: floors.tree,
        level: floors.line,
    }
}

fn try_out(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: Try = input(request)?;
    let wrong = |text: String| PackError::invalid(text).at("/inputs/questions");
    let blob = request
        .blob("questions")
        .ok_or_else(|| wrong("the questions are missing".into()))?;
    let text = String::from_utf8(read_all(host, blob, MOST_TEXT)?)
        .map_err(|_| wrong("this file is not text".into()))?;
    let Pair { large, small, key } = pair(host, request)?;
    let mut questions = Vec::new();
    for (at, line) in text.lines().enumerate().filter(|line| !line.1.is_empty()) {
        let question: Question = serde_json::from_str(line)
            .map_err(|error| wrong(format!("line {}: {error}", at + 1)))?;
        let words = large.words.numbers(&question.prompt)?;
        if words.is_empty() {
            return Err(wrong(format!("line {}: the question is empty", at + 1)));
        }
        questions.push(words);
    }
    let first = questions
        .first()
        .ok_or_else(|| wrong("there are no questions".into()))?;
    let first = &first[..first.len().min(SHORT)];
    let floors = floors(&large.model, &small, first);
    let shape = shape(&input.tree, &floors);
    let models = (&large.model, &small);
    let trial = measure(host, models, &questions, input.most, &shape, floors.line)?;
    host.store_apply(&[StoreOp::Put {
        key,
        value: Bytes(serde_json::to_vec(&trial)?),
        expected: None,
    }])?;
    Ok(Outcome::json(serde_json::to_value(&trial)?))
}

fn ask(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: Ask = input(request)?;
    let Pair { large, small, key } = pair(host, request)?;
    let trial: Option<Trial> = match host.store_get(&key)? {
        Some(entry) => Some(serde_json::from_slice(&entry.value.0)?),
        None => None,
    };
    let way = Trial::best(trial.as_ref(), host.power()?.mains);
    let asked = large.words.numbers(&input.prompt)?;
    let known = trial.as_ref().map(|trial| Floors {
        line: trial.line_floor,
        tree: trial.floor,
    });
    let floors = known.unwrap_or_else(|| {
        let first = &asked[..asked.len().min(SHORT)];
        if first.is_empty() {
            Floors {
                line: 1.0,
                tree: 1.0,
            }
        } else {
            floors(&large.model, &small, first)
        }
    });
    let shape = way.shape(&shape(&input.tree, &floors), floors.line);
    let ends = |word: &u32| large.ends.contains(word);
    let mut told = answer(&large.model, &small, &asked, input.most, &shape, |words| {
        words.iter().any(ends) || host.cancelled()
    });
    let last = told.words.iter().position(ends);
    told.words
        .truncate(last.map_or(told.words.len(), |last| last + 1));
    Ok(Outcome::json(json!({
        "answer": large.words.text(&told.words)?,
        "way": way,
    })))
}

impl Pack for SpeculativeNext {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "try" => try_out(host, request),
            "ask" => ask(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
