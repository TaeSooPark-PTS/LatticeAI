//! Teaches small adapters for a language model on this computer, from samples whose origin is
//! known, and lets none be used that failed its trial.

pub mod card;
pub mod judge;
pub mod learn;

use std::time::{Duration, Instant};

use lattice_pack_sdk::{
    input, read_all, Bytes, Content, ErrorCode, Host, Outcome, OutputFile, Pack, PackError,
    PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use small_model::base::base;
use small_model::math::Dice;
use small_model::talk::Pick;
use small_model::{Adapter, Method};
use training_dataset::{may_learn, sha256, verify, Record, Sample};

use crate::card::{all, chosen, file, forget, keep, Card, Chosen, Entry};
use crate::judge::{questions, unseen, Case};
use crate::learn::{learn, memories, parts, Lessons};

const MOST_TEXT: u64 = 64 << 20;
/// Leaves time to write the file before the application ends the run.
const LONGEST: Duration = Duration::from_secs(55 * 60);
const INLINE: usize = 4 << 20;
const ADAPTER: &str = "adapter_model.safetensors";
const BESIDE: &str = "adapter_config.json";

/// The pack.
#[derive(Debug, Default)]
pub struct LocalLora;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum When {
    Resting,
    Plugged,
}

#[derive(Deserialize)]
struct Teach {
    name: String,
    #[serde(default = "lora")]
    method: Method,
    #[serde(default)]
    four_bits: bool,
    #[serde(default = "rank")]
    rank: usize,
    #[serde(default = "steps")]
    steps: usize,
    #[serde(default = "rate")]
    rate: f32,
    #[serde(default = "batch")]
    batch: usize,
    #[serde(default = "longest")]
    longest: usize,
    #[serde(default = "hold")]
    hold: f32,
    #[serde(default = "resting")]
    when: When,
}

fn lora() -> Method {
    Method::Lora
}

fn rank() -> usize {
    8
}

fn steps() -> usize {
    300
}

fn rate() -> f32 {
    1e-3
}

fn batch() -> usize {
    8
}

fn longest() -> usize {
    256
}

fn hold() -> f32 {
    1.0
}

fn resting() -> When {
    When::Resting
}

#[derive(Deserialize)]
struct Ask {
    prompt: String,
    #[serde(default = "answer")]
    most: usize,
}

fn answer() -> usize {
    128
}

#[derive(Deserialize)]
struct Which {
    sha256: String,
}

#[derive(Serialize)]
struct Shown<'a> {
    sha256: &'a str,
    state: &'static str,
    #[serde(flatten)]
    card: &'a Card,
    trial: Option<&'a judge::Trial>,
}

impl Entry {
    fn state(&self) -> &'static str {
        match &self.trial {
            _ if self.card.steps < self.card.wanted => "unfinished",
            None => "untried",
            Some(trial) if trial.passed => "passed",
            Some(_) => "stopped",
        }
    }

    fn shown(&self) -> Shown<'_> {
        Shown {
            sha256: &self.sha256,
            state: self.state(),
            card: &self.card,
            trial: self.trial.as_ref(),
        }
    }
}

fn text(host: &dyn Host, request: &Request, slot: &str) -> PackResult<String> {
    let place = format!("/inputs/{slot}");
    let blob = request
        .blob(slot)
        .ok_or_else(|| PackError::invalid("a file is missing").at(&place))?;
    String::from_utf8(read_all(host, blob, MOST_TEXT)?)
        .map_err(|_| PackError::invalid("this file is not text").at(place))
}

/// The samples of a version, when every one has its origin and none is a secret.
fn samples(host: &dyn Host, request: &Request) -> PackResult<(Record, Vec<Sample>)> {
    let record: Record = serde_json::from_str(&text(host, request, "record")?)
        .map_err(|error| PackError::invalid(error.to_string()).at("/inputs/record"))?;
    let samples = verify(&record, &text(host, request, "samples")?)
        .map_err(|error| PackError::denied(error.to_string()).at("/inputs/samples"))?;
    if !may_learn(&record.label) {
        return Err(PackError::denied("a secret is never learned from").at("/inputs/record"));
    }
    Ok((record, samples))
}

fn needed(host: &dyn Host, request: &Request) -> PackResult<Chosen> {
    chosen(host, request)?
        .ok_or_else(|| PackError::invalid("the adapter is missing").at("/inputs/adapter"))
}

fn teach(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let started = Instant::now();
    let input: Teach = input(request)?;
    let (record, samples) = samples(host, request)?;
    if !host.power()?.mains {
        let text = "the computer runs from its battery; plug it in first";
        return Err(PackError::new(ErrorCode::Unavailable, text));
    }
    let earlier = chosen(host, request)?;
    let mut base = base(host, request, "model")?;
    let texts: Vec<Vec<u32>> = samples
        .iter()
        .map(|sample| base.words.numbers(&format!("{}\n", sample.text)))
        .collect::<PackResult<_>>()?;
    let texts = parts(&texts, input.longest);
    if texts.is_empty() {
        return Err(PackError::invalid("the samples are empty").at("/inputs/samples"));
    }
    let mut dice = Dice(request.seed);
    let (mut four_bits, mut done, mut wanted) = (input.four_bits, 0, input.steps);
    if let Some(earlier) = &earlier {
        let card = &earlier.entry.card;
        if card.learned != Card::learned(&record) {
            let text = "the earlier adapter learned from another version";
            return Err(PackError::invalid(text).at("/inputs/record"));
        }
        (four_bits, done, wanted) = (card.four_bits, card.steps, card.wanted);
        if done >= wanted {
            wanted = done + input.steps;
        }
    }
    if four_bits {
        base.model.shrink();
    }
    let lessons = Lessons {
        done,
        steps: wanted,
        rate: input.rate,
        batch: input.batch,
        hold: input.hold,
        anytime: input.when == When::Plugged,
        until: started + LONGEST,
    };
    let held = memories(host, &base.model, &base.words, &lessons, &mut dice)?;
    match &earlier {
        Some(earlier) => earlier.on(&mut base)?,
        None => {
            let alpha = 2.0 * input.rank as f32;
            for part in base.model.layers.iter_mut().flat_map(|one| &mut one.parts) {
                let adapter = Adapter::new(part, input.method, input.rank, alpha, &mut dice);
                part.adapter = Some(adapter);
            }
        }
    }
    let learned = learn(host, &mut base.model, &texts, &held, &lessons, &mut dice)?;
    if learned.steps == done {
        let text = "the computer had no time to spare; nothing was learned";
        return Err(PackError::new(ErrorCode::TimedOut, text));
    }
    let (_, worn) = base
        .model
        .worn()
        .ok_or_else(|| PackError::internal("the model has no adapter"))?;
    let beside = serde_json::to_vec_pretty(&worn)?;
    let card = Card {
        format: Card::format(),
        name: input.name,
        made_at_ms: request.now_ms,
        base: base.sha256.clone(),
        four_bits,
        learned: Card::learned(&record),
        label: record.label.clone(),
        rights: record.rights(),
        steps: learned.steps,
        wanted,
        worn,
    };
    let bytes = file(&base.model, &card)?;
    let entry = Entry {
        sha256: sha256(&bytes),
        card,
        trial: None,
    };
    let written = OutputFile {
        name: ADAPTER.into(),
        media_type: "application/octet-stream".into(),
        content: content(bytes)?,
    };
    keep(host, &entry)?;
    let mut outcome = Outcome::json(json!({
        "adapter": entry.shown(),
        "loss": {"before": learned.before, "after": learned.after},
        "seconds": started.elapsed().as_secs_f64(),
    }));
    outcome.files.push(written);
    Ok(outcome.with_file(BESIDE, "application/json", beside))
}

/// A large file goes through the work folder, because an answer has a size limit.
fn content(bytes: Vec<u8>) -> PackResult<Content> {
    if bytes.len() <= INLINE {
        return Ok(Content::Inline(Bytes(bytes)));
    }
    std::fs::write(ADAPTER, bytes).map_err(|error| {
        PackError::new(
            ErrorCode::Unavailable,
            format!("cannot write the file: {error}"),
        )
    })?;
    Ok(Content::File(ADAPTER.into()))
}

fn judge(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let (record, samples) = samples(host, request)?;
    let own = questions(&text(host, request, "questions")?, "questions")?;
    let general = questions(&text(host, request, "general")?, "general")?;
    unseen(&own, &samples)?;
    let chosen = needed(host, request)?;
    if chosen.entry.card.learned != Card::learned(&record) {
        let text = "the adapter learned from another version";
        return Err(PackError::invalid(text).at("/inputs/record"));
    }
    let mut base = base(host, request, "model")?;
    let before = base.model.clone();
    if chosen.entry.card.four_bits {
        base.model.shrink();
    }
    chosen.on(&mut base)?;
    base.model.fold();
    let trial = Case {
        before: &before,
        after: &base.model,
        words: &base.words,
        own: &own,
        general: &general,
        canaries: &record.canaries,
    }
    .judge(host, &mut Dice(request.seed))?;
    let entry = Entry {
        trial: Some(trial),
        ..chosen.entry
    };
    keep(host, &entry)?;
    Ok(Outcome::json(json!({"adapter": entry.shown()})))
}

fn ask(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: Ask = input(request)?;
    let chosen = needed(host, request)?;
    if chosen.entry.state() != "passed" {
        let text = "this adapter has not passed its trial, so it is not used";
        return Err(PackError::denied(text).at("/inputs/adapter"));
    }
    let mut base = base(host, request, "model")?;
    if chosen.entry.card.four_bits {
        base.model.shrink();
    }
    chosen.on(&mut base)?;
    base.model.fold();
    let asked = base.words.numbers(&input.prompt)?;
    let done = |words: &[u32]| words.last().is_some_and(|last| base.ends.contains(last));
    let answer = base
        .model
        .answer(&asked, input.most, &mut Pick::Best, |words| {
            done(words) || host.cancelled()
        });
    Ok(Outcome::json(json!({
        "answer": base.words.text(&answer)?,
        "label": chosen.entry.card.label,
    })))
}

fn adapters(host: &dyn Host) -> PackResult<Outcome> {
    let entries = all(host)?;
    let shown: Vec<_> = entries.iter().map(Entry::shown).collect();
    Ok(Outcome::json(json!({"adapters": shown})))
}

impl Pack for LocalLora {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "teach" => teach(host, request),
            "judge" => judge(host, request),
            "ask" => ask(host, request),
            "adapters" => adapters(host),
            "forget" => {
                let input: Which = input(request)?;
                forget(host, &input.sha256)?;
                Ok(Outcome::json(json!({"forgotten": input.sha256})))
            }
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
