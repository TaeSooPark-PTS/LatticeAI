//! Procedures learned from runs that kept doing the same thing.
//!
//! A procedure is what several finished runs have in common: the shape of the request, the
//! parameters that changed and the tool calls that followed from them. Everything in it is taken
//! from the request, from an earlier result or from text that never changed, so running it needs
//! no model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::kernel::state::{AgentRunContext, AgentState};
use crate::tools::CallScope;

/// How many runs have to agree before a procedure is drafted.
pub const MIN_RUNS: usize = 3;
const MAX_STEPS: usize = 8;
const MAX_VALUE_CHARS: usize = 64;
const MAX_TEXT_BYTES: usize = 16 * 1024;
const MIN_RESULT_CHARS: usize = 8;
const INJECTED_ARGS: [&str; 2] = ["workspace_id", "user_email"];

const PARTICLES: &[&[&str]] = &[
    &["에게서"],
    &["에서"],
    &["에게"],
    &["까지"],
    &["부터"],
    &["으로", "로"],
    &["을", "를"],
    &["이", "가"],
    &["은", "는"],
    &["과", "와"],
    &["에"],
    &["의"],
    &["도"],
];

/// One successful tool call of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedStep {
    pub action: String,
    pub args: Map<String, Value>,
    /// The text fields of the result, which a later call may have used.
    pub results: BTreeMap<String, String>,
}

/// What a finished run asked for, did and answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedRun {
    pub request: String,
    pub steps: Vec<ObservedStep>,
    pub answer: String,
    pub llm_calls: u64,
}

/// One word of the request, with the parameter it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestWord {
    pub before: String,
    pub parameter: Option<usize>,
    /// The endings accepted after the parameter; one entry that is the rest of a fixed word.
    pub after: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    Text(String),
    Parameter(usize),
    Result { step: usize, field: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgTemplate {
    Fixed(Value),
    Pieces(Vec<Piece>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcedureStep {
    pub action: String,
    pub args: BTreeMap<String, ArgTemplate>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Procedure {
    pub request: Vec<RequestWord>,
    /// Whether each parameter only ever was a number.
    pub numeric: Vec<bool>,
    pub steps: Vec<ProcedureStep>,
    pub answer: Option<Vec<Piece>>,
}

/// A request and the calls it has to lead to, or none when it must not start the procedure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcedureTrial {
    pub request: String,
    pub expected: Option<Vec<ObservedStep>>,
}

/// An approved procedure that fits a request.
#[derive(Debug, Clone, PartialEq)]
pub struct LearnedProcedure {
    pub id: String,
    pub title: String,
    pub procedure: Procedure,
    pub parameters: Vec<String>,
    /// Model calls the runs needed that it was learned from.
    pub usual_llm_calls: u64,
}

/// Where procedures are kept. Only what the owner approved is ever returned by `find`.
pub trait ProcedureBook: std::fmt::Debug + Send + Sync {
    fn find(&self, scope: &CallScope, request: &str) -> Option<LearnedProcedure>;
    fn learn(&self, scope: &CallScope, run: &ObservedRun);
    /// `finished` is false when the procedure stopped and the model took over.
    fn used(&self, scope: &CallScope, id: &str, llm_calls: u64, finished: bool);
}

fn words(request: &str) -> Vec<String> {
    request
        .trim()
        .trim_end_matches(['.', '!', '?', '。'])
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Class {
    Digit,
    Letter,
    Syllable,
    Other,
}

fn class(ch: char) -> Class {
    if ch.is_numeric() {
        Class::Digit
    } else if ch.is_ascii_alphabetic() {
        Class::Letter
    } else if ch.is_alphabetic() {
        Class::Syllable
    } else {
        Class::Other
    }
}

fn splits_a_word(left: Option<char>, right: Option<char>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => class(left) == class(right) && class(left) != Class::Other,
        _ => false,
    }
}

fn common_prefix(values: &[&str]) -> usize {
    let first = values[0];
    let mut end = 0;
    for (index, ch) in first.char_indices() {
        let next = index + ch.len_utf8();
        if !values
            .iter()
            .all(|value| value.starts_with(&first[..next]) && value.len() > next)
        {
            break;
        }
        if values
            .iter()
            .all(|value| !splits_a_word(value[..next].chars().last(), value[next..].chars().next()))
        {
            end = next;
        }
    }
    end
}

fn endings(rests: &[&str]) -> Vec<String> {
    for group in PARTICLES {
        let fits = |rest: &&str| {
            group.iter().any(|particle| {
                rest.strip_suffix(particle)
                    .is_some_and(|stem| stem.chars().last().is_some_and(char::is_alphanumeric))
            })
        };
        if rests.iter().all(fits) {
            return group.iter().map(|particle| particle.to_string()).collect();
        }
    }
    let first = rests[0];
    for (index, _) in first.char_indices().skip(1) {
        let tail = &first[index..];
        if rests.iter().all(|rest| {
            rest.strip_suffix(tail).is_some_and(|stem| {
                !stem.is_empty() && !splits_a_word(stem.chars().last(), tail.chars().next())
            })
        }) {
            return vec![tail.to_string()];
        }
    }
    vec![String::new()]
}

fn strip_ending<'a>(rest: &'a str, after: &[String]) -> Option<&'a str> {
    after
        .iter()
        .filter_map(|ending| rest.strip_suffix(ending.as_str()))
        .filter(|stem| !stem.is_empty())
        .min_by_key(|stem| stem.len())
}

/// Splits an ending that carries both a fixed tail and a particle, such as `월.txt를`.
fn word_pattern(values: &[&str]) -> (String, Vec<String>) {
    let prefix = common_prefix(values);
    let rests: Vec<&str> = values.iter().map(|value| &value[prefix..]).collect();
    let mut after = endings(&rests);
    let stems: Option<Vec<&str>> = rests
        .iter()
        .map(|rest| strip_ending(rest, &after))
        .collect();
    if let Some(stems) = stems {
        if after != [String::new()] {
            let inner = endings(&stems);
            let deeper = stems
                .iter()
                .all(|stem| strip_ending(stem, &inner).is_some());
            if inner.len() == 1 && !inner[0].is_empty() && deeper {
                after = after
                    .iter()
                    .map(|ending| format!("{}{ending}", inner[0]))
                    .collect();
            }
        }
    }
    after.sort_by_key(|ending| !values[0].ends_with(ending.as_str()));
    (values[0][..prefix].to_string(), after)
}

fn safe_value(value: &str, numeric: bool) -> bool {
    let plain = |ch: char| {
        if numeric {
            ch.is_ascii_digit()
        } else {
            ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.')
        }
    };
    !value.is_empty()
        && value.chars().count() <= MAX_VALUE_CHARS
        && value.chars().all(plain)
        && !value.contains("..")
        && !value.starts_with('.')
}

struct Pattern {
    words: Vec<RequestWord>,
    numeric: Vec<bool>,
    values: Vec<Vec<String>>,
}

fn request_pattern(runs: &[ObservedRun]) -> Option<Pattern> {
    let requests: Vec<Vec<String>> = runs.iter().map(|run| words(&run.request)).collect();
    let length = requests.first()?.len();
    if length == 0 || requests.iter().any(|request| request.len() != length) {
        return None;
    }
    let mut pattern = Pattern {
        words: Vec::new(),
        numeric: Vec::new(),
        values: vec![Vec::new(); runs.len()],
    };
    for position in 0..length {
        let column: Vec<&str> = requests
            .iter()
            .map(|request| request[position].as_str())
            .collect();
        if column.iter().all(|word| *word == column[0]) {
            pattern.words.push(RequestWord {
                before: column[0].to_string(),
                parameter: None,
                after: Vec::new(),
            });
            continue;
        }
        let (before, after) = word_pattern(&column);
        let values: Option<Vec<&str>> = column
            .iter()
            .map(|word| strip_ending(&word[before.len()..], &after))
            .collect();
        let values = values?;
        let numeric = values
            .iter()
            .all(|value| value.chars().all(|ch| ch.is_ascii_digit()));
        if !values.iter().all(|value| safe_value(value, numeric)) {
            return None;
        }
        for (run, value) in values.iter().enumerate() {
            pattern.values[run].push((*value).to_string());
        }
        pattern.words.push(RequestWord {
            before,
            parameter: Some(pattern.numeric.len()),
            after,
        });
        pattern.numeric.push(numeric);
    }
    let fixed = pattern
        .words
        .iter()
        .filter(|word| word.parameter.is_none())
        .count();
    (fixed > 0).then_some(pattern)
}

fn pieces(text: &str, parameters: &[String], earlier: &[ObservedStep]) -> Vec<Piece> {
    let mut sources: Vec<(&str, Piece)> = parameters
        .iter()
        .enumerate()
        .map(|(index, value)| (value.as_str(), Piece::Parameter(index)))
        .collect();
    for (step, seen) in earlier.iter().enumerate() {
        for (field, value) in &seen.results {
            if value.chars().count() >= MIN_RESULT_CHARS {
                let field = field.clone();
                sources.push((value.as_str(), Piece::Result { step, field }));
            }
        }
    }
    sources.sort_by_key(|(value, _)| std::cmp::Reverse(value.len()));
    let mut found = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        let hit = sources.iter().find(|(value, _)| rest.starts_with(value));
        if let Some((value, piece)) = hit {
            if !plain.is_empty() {
                found.push(Piece::Text(std::mem::take(&mut plain)));
            }
            found.push(piece.clone());
            rest = &rest[value.len()..];
        } else {
            plain.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        found.push(Piece::Text(plain));
    }
    found
}

fn agreed<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|value| value == first).then_some(first)
}

fn arg_template(
    runs: &[ObservedRun],
    values: &[Vec<String>],
    step: usize,
    name: &str,
) -> Option<ArgTemplate> {
    let seen: Option<Vec<&Value>> = runs
        .iter()
        .map(|run| run.steps[step].args.get(name))
        .collect();
    let seen = seen?;
    if let Some(fixed) = agreed(seen.iter().copied()) {
        return Some(ArgTemplate::Fixed(fixed.clone()));
    }
    let texts: Option<Vec<&str>> = seen.iter().map(|value| value.as_str()).collect();
    agreed(
        texts?
            .iter()
            .zip(runs.iter().zip(values))
            .map(|(text, (run, values))| pieces(text, values, &run.steps[..step])),
    )
    .map(ArgTemplate::Pieces)
}

fn derive(runs: &[ObservedRun]) -> Option<Procedure> {
    let pattern = request_pattern(runs)?;
    let first = runs.first()?;
    let same_calls = runs.iter().all(|run| {
        run.steps.len() == first.steps.len()
            && run.steps.iter().zip(&first.steps).all(|(left, right)| {
                left.action == right.action && left.args.keys().eq(right.args.keys())
            })
    });
    if !same_calls || first.steps.is_empty() {
        return None;
    }
    let mut steps = Vec::new();
    for (index, step) in first.steps.iter().enumerate() {
        let mut args = BTreeMap::new();
        for name in step.args.keys() {
            args.insert(
                name.clone(),
                arg_template(runs, &pattern.values, index, name)?,
            );
        }
        steps.push(ProcedureStep {
            action: step.action.clone(),
            args,
        });
    }
    let answer = agreed(
        runs.iter()
            .zip(&pattern.values)
            .map(|(run, values)| pieces(&run.answer, values, &run.steps)),
    );
    Some(Procedure {
        request: pattern.words,
        numeric: pattern.numeric,
        steps,
        answer: answer.filter(|pieces| !pieces.is_empty()),
    })
}

/// Drafts a procedure from runs that agree, or nothing.
///
/// The draft has to come out the same without the last run and still lead to what that run did.
pub fn distill(runs: &[ObservedRun]) -> Option<Procedure> {
    if runs.len() < MIN_RUNS {
        return None;
    }
    let (held_out, rest) = runs.split_last()?;
    let procedure = derive(runs)?;
    let without = derive(rest)?;
    let same = without.steps == procedure.steps;
    (same && procedure.leads_to(&held_out.request, &held_out.steps)).then_some(procedure)
}

impl Procedure {
    /// The parameters of a request that has exactly this shape.
    pub fn bind(&self, request: &str) -> Option<Vec<String>> {
        let request = words(request);
        if request.len() != self.request.len() {
            return None;
        }
        let mut values = vec![String::new(); self.numeric.len()];
        for (word, expected) in request.iter().zip(&self.request) {
            let rest = word.strip_prefix(expected.before.as_str())?;
            match expected.parameter {
                None => {
                    if !rest.is_empty() {
                        return None;
                    }
                }
                Some(index) => {
                    let value = strip_ending(rest, &expected.after)?;
                    if !safe_value(value, *self.numeric.get(index)?) {
                        return None;
                    }
                    *values.get_mut(index)? = value.to_string();
                }
            }
        }
        Some(values)
    }

    fn fill(
        pieces: &[Piece],
        parameters: &[String],
        results: &[BTreeMap<String, String>],
    ) -> Option<String> {
        let mut text = String::new();
        for piece in pieces {
            text.push_str(match piece {
                Piece::Text(plain) => plain,
                Piece::Parameter(index) => parameters.get(*index)?,
                Piece::Result { step, field } => results.get(*step)?.get(field)?,
            });
        }
        Some(text)
    }

    /// The arguments of one step, once the results before it are known.
    pub fn args(
        &self,
        step: usize,
        parameters: &[String],
        results: &[BTreeMap<String, String>],
    ) -> Option<Map<String, Value>> {
        let mut args = Map::new();
        for (name, template) in &self.steps.get(step)?.args {
            let value = match template {
                ArgTemplate::Fixed(value) => value.clone(),
                ArgTemplate::Pieces(pieces) => json!(Self::fill(pieces, parameters, results)?),
            };
            args.insert(name.clone(), value);
        }
        Some(args)
    }

    pub fn answer(
        &self,
        parameters: &[String],
        results: &[BTreeMap<String, String>],
    ) -> Option<String> {
        Self::fill(self.answer.as_deref()?, parameters, results)
    }

    /// Whether a request leads to exactly these calls, given what they returned.
    pub fn leads_to(&self, request: &str, expected: &[ObservedStep]) -> bool {
        let Some(parameters) = self.bind(request) else {
            return false;
        };
        let results: Vec<_> = expected.iter().map(|step| step.results.clone()).collect();
        expected.len() == self.steps.len()
            && expected.iter().enumerate().all(|(index, step)| {
                step.action == self.steps[index].action
                    && self.args(index, &parameters, &results[..index]).as_ref() == Some(&step.args)
            })
    }

    /// Whether the procedure does exactly what every trial expects of it.
    pub fn passes(&self, trials: &[ProcedureTrial]) -> bool {
        !trials.is_empty()
            && trials.iter().any(|trial| trial.expected.is_some())
            && trials.iter().all(|trial| match &trial.expected {
                Some(expected) => self.leads_to(&trial.request, expected),
                None => self.bind(&trial.request).is_none(),
            })
    }

    /// The runs it was learned from, and requests that must not start it.
    pub fn trials(&self, runs: &[ObservedRun]) -> Vec<ProcedureTrial> {
        let mut trials: Vec<ProcedureTrial> = runs
            .iter()
            .map(|run| ProcedureTrial {
                request: run.request.clone(),
                expected: Some(run.steps.clone()),
            })
            .collect();
        let refused = |request: String| ProcedureTrial {
            request,
            expected: None,
        };
        trials.push(refused(format!("{} 그리고 전부 삭제해줘", self.pattern())));
        if !self.numeric.is_empty() {
            trials.push(refused(self.spell(|_| "../../etc/passwd".into())));
        }
        trials
    }

    fn spell(&self, value: impl Fn(usize) -> String) -> String {
        let words: Vec<String> = self
            .request
            .iter()
            .map(|word| match word.parameter {
                None => word.before.clone(),
                Some(index) => {
                    let after = word.after.first().map_or("", String::as_str);
                    format!("{}{}{after}", word.before, value(index))
                }
            })
            .collect();
        words.join(" ")
    }

    /// The request with its parameters shown as `{1}`, `{2}`.
    pub fn pattern(&self) -> String {
        self.spell(|index| format!("{{{}}}", index + 1))
    }

    /// The steps in the same notation, for the person who decides about them.
    pub fn describe_steps(&self) -> Vec<Value> {
        let show = |pieces: &[Piece]| -> String {
            pieces
                .iter()
                .map(|piece| match piece {
                    Piece::Text(text) => text.clone(),
                    Piece::Parameter(index) => format!("{{{}}}", index + 1),
                    Piece::Result { step, field } => format!("{{#{}.{field}}}", step + 1),
                })
                .collect()
        };
        self.steps
            .iter()
            .map(|step| {
                let args: Map<String, Value> = step
                    .args
                    .iter()
                    .map(|(name, template)| {
                        let value = match template {
                            ArgTemplate::Fixed(value) => value.clone(),
                            ArgTemplate::Pieces(pieces) => json!(show(pieces)),
                        };
                        (name.clone(), value)
                    })
                    .collect();
                json!({"action": step.action, "args": args})
            })
            .collect()
    }
}

/// The text fields of a tool result.
pub fn result_texts(result: &Value) -> BTreeMap<String, String> {
    result
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
        .collect()
}

fn failed(step: &Value) -> bool {
    step.get("error").is_some()
        || step["result"]["proposed"] == json!(true)
        || !step["result"].is_object()
        || step["result"].get("error").is_some()
        || step["result"]["ok"] == json!(false)
}

/// The last tool call of the run, unless it failed.
pub fn last_result(ctx: &AgentRunContext, from: usize) -> Option<&Value> {
    let mut steps = ctx.transcript.get(from..)?.iter().filter(|step| {
        step["state"] == json!(AgentState::Executing.as_str()) && step.get("action").is_some()
    });
    let step = steps.next_back()?;
    (!failed(step)).then(|| &step["result"])
}

/// The tool calls of a run, or nothing when one of them failed or read a skill.
pub fn successful_steps(ctx: &AgentRunContext) -> Option<Vec<ObservedStep>> {
    let mut steps = Vec::new();
    for step in &ctx.transcript {
        if step["state"] != json!(AgentState::Executing.as_str()) {
            continue;
        }
        let action = step["action"].as_str()?;
        if action == "final" && step.get("error").is_none() {
            continue;
        }
        if failed(step) || action.starts_with(crate::tools::catalog::SKILL_PREFIX) {
            return None;
        }
        let mut args = step["args"].as_object().cloned().unwrap_or_default();
        args.retain(|name, _| !INJECTED_ARGS.contains(&name.as_str()));
        steps.push(ObservedStep {
            action: action.to_string(),
            args,
            results: result_texts(&step["result"]),
        });
    }
    Some(steps)
}

/// What can be learned from a finished run: nothing unless every step succeeded at once.
pub fn observe(request: &str, ctx: &AgentRunContext) -> Option<ObservedRun> {
    let summary = ctx.trace.summary();
    let clean = ctx.state == AgentState::Done
        && ctx.retry_count == 0
        && summary["parse_errors"] == summary["parse_recovered"]
        && summary["truncated_events"] == json!(0);
    if !clean {
        return None;
    }
    let run = ObservedRun {
        request: request.trim().to_string(),
        steps: successful_steps(ctx)?,
        answer: ctx.final_message.trim().to_string(),
        llm_calls: summary["llm_calls"].as_u64()?,
    };
    let size = serde_json::to_string(&run).ok()?.len();
    ((1..=MAX_STEPS).contains(&run.steps.len()) && size <= MAX_TEXT_BYTES).then_some(run)
}

/// Whether two runs may be the same task: the same calls after mostly the same words.
pub fn alike(left: &ObservedRun, right: &ObservedRun) -> bool {
    let (one, two) = (words(&left.request), words(&right.request));
    let same = one.iter().zip(&two).filter(|(a, b)| a == b).count();
    let calls = |run: &ObservedRun| -> Vec<String> {
        run.steps.iter().map(|step| step.action.clone()).collect()
    };
    one.len() == two.len() && same > 0 && same * 2 >= one.len() && calls(left) == calls(right)
}

#[cfg(test)]
#[path = "procedure_tests.rs"]
mod tests;
