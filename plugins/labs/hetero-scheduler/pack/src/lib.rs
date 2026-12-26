//! Shares the work of a language model between the main processor and the graphics processors.
//! Every processor is measured first, and a plan says which layers go where.

pub mod card;
pub mod plan;
pub mod work;

use std::time::Instant;

use lattice_pack_sdk::{input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};
use serde_json::json;
use small_model::base::{base, Base};
use small_model::meter::Meter;

use crate::card::{cards, Card, PIECE};
use crate::plan::{alone, best, Aim, Costs, Plan, Text, WORTH};
use crate::work::{layer_bytes, measure, Crew, Told};

/// Words of a question and its answer together.
pub const ROOM: usize = 8192;
/// Words of the pretended text when only the processors are asked for.
const USUAL: (usize, usize) = (512, 128);

/// The pack.
#[derive(Debug, Default)]
pub struct HeteroScheduler;

fn most() -> usize {
    128
}

fn room_mib() -> u64 {
    4096
}

/// What the processors take, from a meter at the plug or the maker's figures.
#[derive(Debug, Clone, Deserialize)]
struct Watts {
    idle: f64,
    main: f64,
    graphics: f64,
}

#[derive(Debug, Clone, Deserialize)]
struct Settings {
    #[serde(default)]
    aim: Aim,
    #[serde(default = "room_mib")]
    graphics_mib: u64,
    watts: Option<Watts>,
    /// Uses a graphics processor that the main processor only plays.
    #[serde(default)]
    played: bool,
}

#[derive(Deserialize)]
struct Ask {
    prompt: String,
    #[serde(default = "most")]
    most: usize,
    #[serde(default)]
    compare: bool,
    #[serde(flatten)]
    settings: Settings,
}

/// A processor and what the plan gives it.
#[derive(Debug, Serialize)]
struct Processor {
    name: String,
    piece_ms: f64,
    word_ms: f64,
    trip_ms: f64,
    room_layers: usize,
    question_layers: usize,
    answer_layers: usize,
}

/// One processor alone, or the plan, as it really ran.
#[derive(Debug, Clone, Serialize)]
struct Run {
    name: String,
    seconds: f64,
    joules_per_word: Option<f64>,
    same: bool,
}

struct Ready {
    base: Base,
    cards: Vec<Card>,
    costs: Vec<Costs>,
    plan: Plan,
    text: Text,
}

fn ready(
    host: &dyn Host,
    request: &Request,
    settings: &Settings,
    (asked, most): (Option<&str>, usize),
) -> PackResult<(Ready, Vec<u32>)> {
    if settings.aim == Aim::Saving && settings.watts.is_none() {
        let text = "a saving plan needs to know what the processors take";
        return Err(PackError::invalid(text).at("/watts"));
    }
    let base = base(host, request, "model")?;
    let asked = match asked {
        Some(asked) => base.words.numbers(asked)?,
        None => vec![0; USUAL.0],
    };
    let config = &base.model.config;
    let room = asked.len() + most;
    if asked.is_empty() || room > ROOM {
        let text = format!("the question must have 1 to {} words", ROOM - most);
        return Err(PackError::invalid(text).at("/prompt"));
    }
    host.progress(200, "measuring the processors");
    let mut cards = cards(settings.played)?;
    cards.retain(|card| card.takes(config));
    let layers = base.model.layers.len();
    let fits = settings.graphics_mib * (1 << 20) / layer_bytes(config, room) as u64;
    let mut costs = vec![measure(&base.model, None, room, layers)?];
    for card in &cards {
        costs.push(measure(&base.model, Some(card), room, fits as usize)?);
    }
    if let Some(watts) = &settings.watts {
        for (at, cost) in costs.iter_mut().enumerate() {
            cost.watts = Some(if at == 0 { watts.main } else { watts.graphics });
        }
    }
    let text = Text {
        pieces: (asked.len() - 1).div_ceil(PIECE),
        words: most,
        memory: (2 * config.groups * config.head) as f64 / config.width as f64,
        idle: settings.watts.as_ref().map_or(0.0, |watts| watts.idle),
    };
    let plan = best(&costs, layers, &text, settings.aim)
        .ok_or_else(|| PackError::internal("the model fits nowhere"))?;
    let ready = Ready {
        base,
        cards,
        costs,
        plan,
        text,
    };
    Ok((ready, asked))
}

impl Ready {
    fn name(&self, at: usize) -> String {
        let card = at.checked_sub(1).map(|at| self.cards[at].name.clone());
        card.unwrap_or_else(|| "main processor".to_string())
    }

    fn processors(&self) -> Vec<Processor> {
        let each = self.costs.iter().enumerate();
        each.map(|(at, cost)| Processor {
            name: self.name(at),
            piece_ms: cost.piece * 1e3,
            word_ms: cost.word * 1e3,
            trip_ms: cost.word_trip * 1e3,
            room_layers: cost.most,
            question_layers: self.plan.question[at],
            answer_layers: self.plan.answer[at],
        })
        .collect()
    }

    /// Runs a plan. The energy counts only where the meter sees every processor of the plan.
    fn run(
        &self,
        host: &dyn Host,
        plan: &Plan,
        asked: &[u32],
        most: usize,
    ) -> PackResult<(Told, Option<f64>)> {
        let shares = (&plan.question, &plan.answer);
        let model = &self.base.model;
        let crew = Crew::new(model, &self.cards, shares, asked.len() + most)?;
        let before = Meter.joules();
        let ends = |words: &[u32]| {
            words
                .last()
                .is_none_or(|word| !self.base.ends.contains(word))
        };
        let told = crew.answer(asked, most, &|| host.cancelled(), ends)?;
        let used = |at: usize| plan.question[at] + plan.answer[at] > 0;
        let seen = (self.cards.iter().enumerate())
            .all(|(at, card)| (card.shared && Meter::SEES_GRAPHICS) || !used(at + 1));
        let joules = Meter.since(before).filter(|_| seen);
        Ok((told, joules))
    }
}

fn look(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let settings: Settings = input(request)?;
    let (ready, _) = ready(host, request, &settings, (None, USUAL.1))?;
    let layers = ready.base.model.layers.len();
    let single = alone(&ready.costs, layers, &ready.text);
    let single = single.into_iter().flatten();
    let fastest = single
        .map(|plan| plan.seconds)
        .fold(f64::INFINITY, f64::min);
    Ok(Outcome::json(json!({
        "processors": ready.processors(),
        "layers": layers,
        "expected_speed_gain": fastest / ready.plan.seconds,
        "neural_processors": false,
    })))
}

fn ask(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: Ask = input(request)?;
    let text = (Some(&input.prompt[..]), input.most);
    let (ready, asked) = ready(host, request, &input.settings, text)?;
    let layers = ready.base.model.layers.len();
    host.progress(400, "answering");
    let start = Instant::now();
    let (told, joules) = ready.run(host, &ready.plan, &asked, input.most)?;
    let row = |name: String, one: &Told, joules: Option<f64>| Run {
        name,
        seconds: one.question_seconds + one.answer_seconds,
        joules_per_word: joules.map(|joules| joules / one.words.len() as f64),
        same: one.words == told.words,
    };
    let own = row("plan".to_string(), &told, joules);
    let mut runs = Vec::new();
    if input.compare {
        for (at, plan) in alone(&ready.costs, layers, &ready.text).iter().enumerate() {
            let Some(plan) = plan else { continue };
            host.progress(600, "comparing with one processor");
            let (one, joules) = ready.run(host, plan, &asked, input.most)?;
            runs.push(row(ready.name(at), &one, joules));
        }
    }
    let least = |value: fn(&Run) -> Option<f64>| runs.iter().filter_map(value).reduce(f64::min);
    let speed = least(|run| Some(run.seconds)).map(|one| one / own.seconds);
    let energy = least(|run| run.joules_per_word).zip(own.joules_per_word);
    let energy = energy.map(|(one, own)| one / own);
    let same = input.compare.then(|| runs.iter().all(|run| run.same));
    Ok(Outcome::json(json!({
        "answer": ready.base.words.text(&told.words)?,
        "processors": ready.processors(),
        "question_words_per_second": (asked.len() - 1) as f64 / told.question_seconds.max(1e-9),
        "answer_words_per_second": told.words.len() as f64 / told.answer_seconds.max(1e-9),
        "seconds": start.elapsed().as_secs_f64(),
        "plan": own,
        "alone": runs,
        "speed_gain": speed,
        "energy_gain": energy,
        "same": same,
        "reached": energy.map(|gain| gain >= WORTH && same == Some(true)),
    })))
}

impl Pack for HeteroScheduler {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "look" => look(host, request),
            "ask" => ask(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
