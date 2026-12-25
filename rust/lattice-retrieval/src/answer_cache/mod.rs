//! Gives an earlier answer again when the same reader asks the same question about the same
//! records.
//!
//! An answer is reused only when all of this holds:
//! - the workspace, the reader, what the reader may see, the model, its settings and the whole
//!   context are identical;
//! - nothing that the answer may rest on was withdrawn since it was written;
//! - the question is the same (see [`question`]); particles may differ only when a real embedding
//!   model also finds the two questions nearly identical;
//! - neither the question nor the answer speaks of a moment such as "today";
//! - the question asks for an answer, not for something new to be written.

mod question;
#[cfg(test)]
mod rewording;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_base::pytext::clean_text;
use lattice_base::runtime::hex_lower;
use lattice_base::store::{CoreError, Store};
use lattice_graph_store::cag::{CagStore, KeptAnswer, NewAnswer};
use lattice_store_api::answers::{AnswerAsk, AnswerFence, AnswerMemory, EarlierAnswer, Echoes};
use sha2::{Digest, Sha256};

use question::Sameness;

/// Set to `0` to answer every question anew.
pub const ANSWER_CACHE_ENV: &str = "LATTICEAI_ANSWER_CACHE";

/// How alike two reworded questions must be to one embedding model.
const MIN_COSINE: f64 = 0.92;

/// Answers kept in `cag.sqlite`, next to the graph they were read from.
#[derive(Debug)]
pub struct AnswerCache {
    graph: Arc<Store>,
    kept: CagStore,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

/// Digest of everything that decides an answer besides the wording of the question.
fn bucket(ask: &AnswerAsk<'_>) -> String {
    let mut digest = Sha256::new();
    let mut part = |text: Option<&str>| {
        digest.update(
            text.map_or(u64::MAX, |text| text.len() as u64)
                .to_le_bytes(),
        );
        digest.update(text.unwrap_or_default());
    };
    part(Some(env!("CARGO_PKG_VERSION")));
    part(ask.workspace);
    part(ask.reader);
    let allowed = ask.allowed.map(|allowed| allowed.len().to_string());
    part(allowed.as_deref());
    for scope in ask.allowed.into_iter().flatten() {
        part(Some(scope));
    }
    for condition in ask.conditions {
        part(Some(condition));
    }
    hex_lower(&digest.finalize())
}

fn cosine(left: &[f64], right: &[f32]) -> f64 {
    if left.len() != right.len() {
        return 0.0;
    }
    let (mut dot, mut own, mut other) = (0.0, 0.0, 0.0);
    for (one, two) in left.iter().zip(right) {
        let two = f64::from(*two);
        dot += one * two;
        own += one * one;
        other += two * two;
    }
    let scale = (own * other).sqrt();
    if scale > 0.0 {
        dot / scale
    } else {
        0.0
    }
}

fn answers_it(ask: &AnswerAsk<'_>, folded: &str, kept: &KeptAnswer) -> bool {
    match question::compare(folded, &kept.question) {
        Sameness::Exact => true,
        Sameness::Different => false,
        Sameness::Reworded => ask.vector.is_some_and(|vector| {
            vector.model_id == kept.model_id && cosine(vector.values, &kept.vector) >= MIN_COSINE
        }),
    }
}

impl AnswerCache {
    /// Opens the cache for `graph`, or `None` when it is switched off.
    pub fn from_env(graph: Arc<Store>, path: &Path) -> Option<Result<Self, CoreError>> {
        let off = std::env::var(ANSWER_CACHE_ENV)
            .is_ok_and(|value| matches!(value.trim(), "0" | "false" | "off" | "no"));
        (!off).then(|| Self::open(graph, path))
    }

    pub fn open(graph: Arc<Store>, path: &Path) -> Result<Self, CoreError> {
        Ok(Self {
            graph,
            kept: CagStore::open(path)?,
        })
    }

    fn follow(&self) -> Result<Option<AnswerFence>, CoreError> {
        self.graph.with_read_conn(|conn| self.kept.follow(conn))
    }

    /// Deletes the answers that may not be given again.
    pub fn sweep(&self) -> Result<usize, CoreError> {
        self.follow()?;
        self.kept.sweep(now_ms())
    }
}

impl AnswerMemory for AnswerCache {
    fn fence(&self) -> Option<AnswerFence> {
        self.follow().ok().flatten()
    }

    fn echoes(&self, reader: Option<&str>, workspace: Option<&str>, question: &str) -> Echoes {
        if question::is_of_the_moment(question) || question::is_creative(question) {
            return Arc::new(|_| false);
        }
        let folded = question::folded(question);
        let same = move |other: &str| question::compare(&folded, other) != Sameness::Different;
        let answers: Vec<String> = self
            .kept
            .exchanges(reader, workspace)
            .unwrap_or_default()
            .into_iter()
            .filter(|(asked, _)| same(asked))
            .map(|(_, answer)| clean_text(&answer))
            .collect();
        Arc::new(move |recorded| {
            let text = clean_text(recorded.text);
            !text.is_empty()
                && (same(&question::folded(&text))
                    || !recorded.by_person && answers.iter().any(|answer| answer.contains(&text)))
        })
    }

    fn recall(&self, ask: &AnswerAsk<'_>) -> Option<EarlierAnswer> {
        if question::is_of_the_moment(ask.question) || question::is_creative(ask.question) {
            return None;
        }
        let fence = self.fence()?;
        let folded = question::folded(ask.question);
        let now = now_ms();
        let found = self
            .kept
            .answers(&fence, &bucket(ask), now)
            .ok()?
            .into_iter()
            .find(|kept| answers_it(ask, &folded, kept))?;
        let _ = self.kept.used(found.id, now);
        Some(EarlierAnswer {
            text: found.answer,
            kept_at_ms: found.kept_at_ms,
        })
    }

    fn keep(&self, ask: &AnswerAsk<'_>, answer: &str) -> bool {
        let folded = question::folded(ask.question);
        if folded.is_empty()
            || answer.trim().is_empty()
            || question::is_of_the_moment(ask.question)
            || question::is_creative(ask.question)
            || question::is_of_the_moment(answer)
            || self.fence().is_none()
        {
            return false;
        }
        let vector: Vec<f32> = ask
            .vector
            .iter()
            .flat_map(|vector| vector.values.iter().map(|value| *value as f32))
            .collect();
        let new = NewAnswer {
            bucket: &bucket(ask),
            workspace: ask.workspace,
            reader: ask.reader,
            slots: ask.slots,
            question: &folded,
            answer,
            model_id: ask.vector.map_or("", |vector| vector.model_id),
            vector: &vector,
        };
        self.kept.keep(&ask.fence, &new, now_ms()).unwrap_or(false)
    }

    fn forget(&self, reader: Option<&str>) {
        let _ = self.kept.forget(reader);
    }
}
