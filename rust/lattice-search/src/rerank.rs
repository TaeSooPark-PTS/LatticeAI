use std::time::{Duration, Instant};

use lattice_base::pytext::{round6, truncate_chars};
use lattice_egress::text_models::{TextModelError, TextModels};
use serde_json::{json, Map, Value};

pub const RERANK_UNAVAILABLE: &str = "rerank_unavailable";
pub const RERANK_ENV: &str = "LATTICEAI_RERANK";
pub const RERANK_TIMEOUT_ENV: &str = "LATTICEAI_RERANK_TIMEOUT_MS";
pub const RERANK_CANDIDATES_ENV: &str = "LATTICEAI_RERANK_CANDIDATES";
pub const RERANK_PROMOTE_ENV: &str = "LATTICEAI_RERANK_PROMOTE";
pub const DEFAULT_RERANK_TIMEOUT_MS: u64 = 2_000;
pub const DEFAULT_RERANK_CANDIDATES: usize = 20;
pub const DEFAULT_RERANK_PROMOTE: usize = 5;
pub const MAX_RERANK_CANDIDATES: usize = 64;
pub const RERANK_DOCUMENT_CHARS: usize = 1_200;
pub const STRATEGY_CROSS_ENCODER: &str = "cross_encoder";
pub const STRATEGY_RRF: &str = "rrf";
/// Why a clear order is left as it is.
pub const RERANK_NOT_NEEDED: &str = "rerank_not_needed";
const ALWAYS: &str = "always";
/// How far the best match has to be ahead of the next, as a share of its own score.
const CLEAR_LEAD: f64 = 0.2;
const CHANNELS: [&str; 3] = ["keyword", "vector", "graph"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerankConfig {
    pub enabled: bool,
    /// Asks the model even when the order is already clear.
    pub always: bool,
    pub timeout: Duration,
    pub candidates: usize,
    pub promote: usize,
}

impl Default for RerankConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            always: false,
            timeout: Duration::from_millis(DEFAULT_RERANK_TIMEOUT_MS),
            candidates: DEFAULT_RERANK_CANDIDATES,
            promote: DEFAULT_RERANK_PROMOTE,
        }
    }
}

fn parse_switch(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "0" | "false" | "no" | "off" | "disabled" => Some(false),
        "1" | "true" | "yes" | "on" | "auto" | "enabled" | ALWAYS => Some(true),
        _ => None,
    }
}

impl RerankConfig {
    pub fn from_env() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let defaults = Self::default();
        let number = |key: &str| {
            lookup(key)
                .and_then(|raw| raw.trim().parse::<u64>().ok())
                .filter(|value| *value > 0)
        };
        let enabled = lookup(RERANK_ENV)
            .and_then(|raw| parse_switch(&raw))
            .unwrap_or(defaults.enabled);
        let timeout_ms = number(RERANK_TIMEOUT_ENV)
            .unwrap_or(DEFAULT_RERANK_TIMEOUT_MS)
            .clamp(50, 15_000);
        let candidates = number(RERANK_CANDIDATES_ENV)
            .map(|value| value as usize)
            .unwrap_or(defaults.candidates)
            .clamp(2, MAX_RERANK_CANDIDATES);
        let promote = number(RERANK_PROMOTE_ENV)
            .map(|value| value as usize)
            .unwrap_or(defaults.promote)
            .clamp(1, candidates);
        Self {
            enabled,
            always: lookup(RERANK_ENV).is_some_and(|raw| raw.trim().eq_ignore_ascii_case(ALWAYS)),
            timeout: Duration::from_millis(timeout_ms),
            candidates,
            promote,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RerankOutcome {
    pub applied: bool,
    pub strategy: &'static str,
    pub reason: Option<String>,
    pub model_id: Option<String>,
    pub candidates: usize,
    pub promoted: Vec<String>,
    pub elapsed_ms: u64,
}

impl RerankOutcome {
    fn fallback(reason: impl Into<String>, candidates: usize, started: Instant) -> Self {
        Self {
            applied: false,
            strategy: STRATEGY_RRF,
            reason: Some(reason.into()),
            model_id: None,
            candidates,
            promoted: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        }
    }

    pub fn as_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("applied".into(), json!(self.applied));
        out.insert("strategy".into(), json!(self.strategy));
        out.insert("reason".into(), json!(self.reason));
        out.insert("model_id".into(), json!(self.model_id));
        out.insert("candidates".into(), json!(self.candidates));
        out.insert("promoted".into(), json!(self.promoted));
        out.insert("elapsed_ms".into(), json!(self.elapsed_ms));
        Value::Object(out)
    }
}

fn text_field(item: &Value, key: &str) -> String {
    item.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string()
}

pub fn candidate_text(item: &Value) -> String {
    let title = text_field(item, "title");
    let body = ["summary", "snippet", "text", "content"]
        .iter()
        .map(|key| text_field(item, key))
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let joined = match (title.is_empty(), body.is_empty()) {
        (false, false) => format!("{title}: {body}"),
        (false, true) => title,
        (true, _) => body,
    };
    truncate_chars(&joined, RERANK_DOCUMENT_CHARS)
}

fn match_id(item: &Value) -> String {
    item.get("id")
        .or_else(|| item.get("node_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub fn apply_rerank_scores(
    matches: &mut Vec<Value>,
    scores: &[f64],
    promote: usize,
) -> Vec<String> {
    let rescored = scores.len().min(matches.len());
    if rescored == 0 || promote == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..rescored).collect();
    order.sort_by(|left, right| {
        scores[*right]
            .partial_cmp(&scores[*left])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.cmp(right))
    });
    let promoted_indices: Vec<usize> = order.into_iter().take(promote.min(rescored)).collect();
    for (index, item) in matches.iter_mut().enumerate().take(rescored) {
        if let Some(object) = item.as_object_mut() {
            object.insert("rerank_score".into(), json!(round6(scores[index])));
            object.insert(
                "rerank_promoted".into(),
                json!(promoted_indices.contains(&index)),
            );
        }
    }
    let original = std::mem::take(matches);
    let mut promoted_ids = Vec::with_capacity(promoted_indices.len());
    for index in &promoted_indices {
        promoted_ids.push(match_id(&original[*index]));
        matches.push(original[*index].clone());
    }
    for (index, item) in original.into_iter().enumerate() {
        if !promoted_indices.contains(&index) {
            matches.push(item);
        }
    }
    promoted_ids
}

fn channel_score(item: &Value, channel: &str) -> f64 {
    item["source_scores"][channel].as_f64().unwrap_or(0.0)
}

/// Fewer candidates than this cost so little that they are always compared.
const FEWEST_TO_SKIP: usize = 3;

/// Whether the first match leads every channel that found anything, at least two of them, and is
/// well ahead of the next one overall.
fn order_is_clear(matches: &[Value]) -> bool {
    let [first, rest @ ..] = matches else {
        return false;
    };
    let score = |item: &Value| item["score"].as_f64().unwrap_or(0.0);
    let best = score(first);
    let next = rest.iter().map(score).fold(0.0, f64::max);
    if best <= 0.0 || best - next < best * CLEAR_LEAD {
        return false;
    }
    let leads = CHANNELS
        .iter()
        .filter(|channel| channel_score(first, channel) > 0.0)
        .count();
    leads >= 2
        && CHANNELS.iter().all(|channel| {
            let own = channel_score(first, channel);
            rest.iter().all(|item| channel_score(item, channel) <= own)
        })
}

pub fn rerank_candidate_count(
    query: &str,
    matches: &[Value],
    config: &RerankConfig,
) -> Result<usize, &'static str> {
    let candidates = matches.len().min(config.candidates);
    if !config.enabled {
        return Err("rerank_disabled");
    }
    if query.trim().is_empty() || candidates < 2 {
        return Err("rerank_too_few_candidates");
    }
    if !config.always && candidates >= FEWEST_TO_SKIP && order_is_clear(&matches[..candidates]) {
        return Err(RERANK_NOT_NEEDED);
    }
    Ok(candidates)
}

pub fn rerank_candidate_documents(
    matches: &[Value],
    candidates: usize,
) -> Result<Vec<String>, &'static str> {
    let documents: Vec<String> = matches[..candidates.min(matches.len())]
        .iter()
        .map(candidate_text)
        .collect();
    if documents.iter().all(String::is_empty) {
        return Err("rerank_candidates_without_text");
    }
    Ok(documents)
}

pub async fn rerank_matches(
    models: &TextModels,
    query: &str,
    matches: &mut Vec<Value>,
    config: &RerankConfig,
) -> RerankOutcome {
    let started = Instant::now();
    let candidates = match rerank_candidate_count(query, matches, config) {
        Ok(candidates) => candidates,
        Err(reason) => {
            let candidates = matches.len().min(config.candidates);
            return RerankOutcome::fallback(reason, candidates, started);
        }
    };
    let query = query.trim();
    let documents = match rerank_candidate_documents(matches, candidates) {
        Ok(documents) => documents,
        Err(reason) => return RerankOutcome::fallback(reason, candidates, started),
    };
    let call = models.rerank(query, &documents);
    let scored = match tokio::time::timeout(config.timeout, call).await {
        Err(_) => {
            return RerankOutcome::fallback(
                format!("rerank_timeout_after_{}ms", config.timeout.as_millis()),
                candidates,
                started,
            )
        }
        Ok(Err(TextModelError::Unavailable(_))) => {
            return RerankOutcome::fallback(RERANK_UNAVAILABLE, candidates, started)
        }
        Ok(Err(TextModelError::Failed {
            message,
            transient: true,
        })) => {
            return RerankOutcome::fallback(
                format!("rerank_failed: {message}"),
                candidates,
                started,
            )
        }
        Ok(Err(TextModelError::Failed { message, .. })) => {
            return RerankOutcome::fallback(
                format!("rerank_invalid: {message}"),
                candidates,
                started,
            )
        }
        Ok(Ok(scored)) => scored,
    };
    let promoted = apply_rerank_scores(matches, &scored.scores, config.promote);
    RerankOutcome {
        applied: true,
        strategy: STRATEGY_CROSS_ENCODER,
        reason: None,
        model_id: Some(scored.model_id),
        candidates,
        promoted,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }
}

pub async fn rerank_report(
    models: &TextModels,
    query: &str,
    report: &mut Value,
    config: &RerankConfig,
) -> RerankOutcome {
    let taken = report
        .get_mut("matches")
        .and_then(Value::as_array_mut)
        .map(std::mem::take);
    let had_matches = taken.is_some();
    let mut matches = taken.unwrap_or_default();
    let outcome = rerank_matches(models, query, &mut matches, config).await;
    if let Some(object) = report.as_object_mut() {
        if had_matches {
            object.insert("matches".into(), Value::Array(matches));
        }
        object.insert("rerank".into(), outcome.as_json());
    }
    outcome
}

fn provisional_title(title: &str) -> bool {
    title.split(|c: char| !c.is_alphanumeric()).any(|word| {
        word.eq_ignore_ascii_case("draft")
            || word.eq_ignore_ascii_case("unverified")
            || matches!(word, "초안" | "미검증")
    })
}

pub(crate) fn rank_source_status(query: &str, matches: &mut [Value]) {
    let Some(best) = matches.first().and_then(|item| item["score"].as_f64()) else {
        return;
    };
    let conflict = crate::grounding::seeks_disagreement(query);
    let alias = if conflict {
        matches.iter().take(5).find_map(|item| {
            let name = crate::bm25::title_alias(item["title"].as_str()?, query)?;
            Some((format!("{name} "), item["score"].as_f64()?))
        })
    } else {
        None
    };
    for item in matches.iter_mut() {
        let Some(title) = item["title"].as_str() else {
            continue;
        };
        if !provisional_title(title) {
            continue;
        }
        let Some(score) = item["score"].as_f64() else {
            continue;
        };
        let adjusted = match &alias {
            Some((prefix, anchor)) if title.starts_with(prefix) => score.max(anchor * 0.85),
            _ if !conflict && score > best * 0.40 => best * 0.40,
            _ => continue,
        };
        item["source_scores"]["source_status_delta"] = json!(round6(adjusted - score));
        item["score"] = json!(adjusted);
    }
    matches.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap_or_default()
            .total_cmp(&a["score"].as_f64().unwrap_or_default())
    });
}

#[cfg(test)]
#[path = "rerank_tests.rs"]
mod tests;
