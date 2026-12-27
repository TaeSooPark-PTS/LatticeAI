use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Default)]
pub struct ProgressUpdate {
    pub percent: Option<f64>,
    pub detail: Option<String>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<f64>,
    pub eta_seconds: Option<f64>,
    pub file: Option<String>,
    pub gated_fallback: Option<bool>,
    pub fallback_repo: Option<String>,
    pub indeterminate: bool,
}

fn round_to(value: f64, places: i32) -> f64 {
    let factor = 10f64.powi(places);
    (value * factor).round() / factor
}

pub fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn payload(stage: &str, message: &str, update: &ProgressUpdate) -> Value {
    let mut out = Map::new();
    out.insert("stage".into(), json!(stage));
    out.insert("message".into(), json!(message));
    out.insert("indeterminate".into(), json!(update.indeterminate));
    out.insert("ts".into(), json!(now_seconds()));
    if let Some(percent) = update.percent {
        out.insert(
            "percent".into(),
            json!(round_to(percent, 1).clamp(0.0, 100.0)),
        );
    }
    if let Some(detail) = update.detail.as_ref().filter(|detail| !detail.is_empty()) {
        out.insert("detail".into(), json!(detail));
    }
    if let Some(bytes) = update.downloaded_bytes {
        out.insert("downloaded_bytes".into(), json!(bytes));
    }
    if let Some(bytes) = update.total_bytes {
        out.insert("total_bytes".into(), json!(bytes));
    }
    if let Some(speed) = update.speed_bps {
        let clean = round_to(speed.max(0.0), 2);
        out.insert("speed_bps".into(), json!(clean));
        out.insert(
            "speed_mbps".into(),
            json!(round_to(clean / (1024.0 * 1024.0), 2)),
        );
    }
    if let Some(eta) = update.eta_seconds {
        out.insert("eta_seconds".into(), json!(eta.max(0.0).round()));
    }
    if let Some(file) = &update.file {
        out.insert("file".into(), json!(file));
        out.insert("current_file".into(), json!(file));
    }
    if let Some(gated) = update.gated_fallback {
        out.insert("gated_fallback".into(), json!(gated));
    }
    if let Some(repo) = update
        .fallback_repo
        .as_ref()
        .filter(|repo| !repo.is_empty())
    {
        out.insert("fallback_repo".into(), json!(repo));
    }
    Value::Object(out)
}

pub type ProgressSink = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Default)]
struct BoardState {
    snapshots: BTreeMap<String, Value>,
    cancelled: BTreeSet<String>,
    loading: BTreeSet<String>,
}

#[derive(Clone, Default)]
pub struct DownloadBoard {
    state: Arc<Mutex<BoardState>>,
}

const PROVIDER_PREFIXES: [&str; 7] = [
    "local_mlx",
    "mlx",
    "omlx",
    "huggingface",
    "ollama",
    "vllm",
    "llamacpp",
];

pub fn cancel_key(model_id: &str) -> String {
    let raw = model_id.trim().to_ascii_lowercase();
    match raw.split_once(':') {
        Some((provider, rest)) if PROVIDER_PREFIXES.contains(&provider) => rest.trim().to_string(),
        _ => raw,
    }
}

pub(super) struct LoadGuard<'a> {
    board: &'a DownloadBoard,
    keys: BTreeSet<String>,
}

impl Drop for LoadGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.board.lock();
        for key in &self.keys {
            state.loading.remove(key);
        }
    }
}

impl DownloadBoard {
    pub(super) fn begin_model_load(
        &self,
        requested: &[&str],
        mirrors: &[String],
        draft: Option<&str>,
    ) -> Option<LoadGuard<'_>> {
        let mut ids = requested.to_vec();
        ids.extend(mirrors.iter().map(String::as_str));
        let combined: Vec<_> = draft
            .into_iter()
            .flat_map(|draft| ids.iter().map(move |id| format!("{id}_{draft}")))
            .collect();
        ids.extend(combined.iter().map(String::as_str));
        self.begin_load(&ids)
    }

    fn begin_load(&self, ids: &[&str]) -> Option<LoadGuard<'_>> {
        let keys: BTreeSet<_> = ids
            .iter()
            .map(|id| cancel_key(id))
            .filter(|key| !key.is_empty())
            .collect();
        let mut state = self.lock();
        if !state.loading.is_disjoint(&keys) {
            return None;
        }
        state.cancelled.remove("*");
        for key in &keys {
            state.cancelled.remove(key);
            state.loading.insert(key.clone());
        }
        Some(LoadGuard { board: self, keys })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BoardState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn record(&self, model_id: Option<&str>, snapshot: &Value) {
        let key = model_id
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string)
            .or_else(|| {
                snapshot
                    .get("fallback_repo")
                    .or_else(|| snapshot.get("detail"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "_latest".into());
        let mut state = self.lock();
        state.snapshots.insert(key, snapshot.clone());
        state.snapshots.insert("_latest".into(), snapshot.clone());
    }

    pub fn latest(&self) -> Value {
        self.lock()
            .snapshots
            .get("_latest")
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    pub fn request_cancel(&self, model_id: &str) {
        let mut state = self.lock();
        let key = cancel_key(model_id);
        if key.is_empty() || key == "*" {
            let loading = state.loading.clone();
            state.cancelled.extend(loading);
            state.cancelled.insert("*".into());
        } else {
            state.cancelled.insert(key);
        }
    }

    pub fn clear_cancel(&self, model_id: &str) {
        let mut state = self.lock();
        let key = cancel_key(model_id);
        if !state.loading.contains(&key) {
            state.cancelled.remove(&key);
        }
        state.cancelled.remove("*");
    }

    pub fn is_cancelled(&self, candidates: &[&str]) -> bool {
        !self.unless_cancelled(candidates, || {})
    }

    pub(super) fn unless_cancelled(&self, candidates: &[&str], commit: impl FnOnce()) -> bool {
        let state = self.lock();
        if state.cancelled.contains("*")
            || candidates
                .iter()
                .any(|item| state.cancelled.contains(&cancel_key(item)))
        {
            return false;
        }
        commit();
        true
    }

    pub fn sink(&self, model_id: String, forward: Option<ProgressSink>) -> ProgressSink {
        let board = self.clone();
        Arc::new(move |event: Value| {
            board.record(Some(&model_id), &event);
            if let Some(forward) = &forward {
                forward(event);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_round_and_clamp_like_the_contract() {
        let value = payload(
            "download",
            "m",
            &ProgressUpdate {
                percent: Some(120.04),
                speed_bps: Some(2_097_152.0),
                eta_seconds: Some(3.6),
                file: Some("a.bin".into()),
                ..ProgressUpdate::default()
            },
        );
        assert_eq!(value["percent"], json!(100.0));
        assert_eq!(value["speed_mbps"], json!(2.0));
        assert_eq!(value["eta_seconds"], json!(4.0));
        assert_eq!(value["current_file"], "a.bin");
        assert!(value.get("detail").is_none());
    }

    #[test]
    fn concurrent_loads_cannot_clear_a_pending_cancellation() {
        let board = DownloadBoard::default();
        let active = board.begin_load(&["mlx:org/a", "alias"]).unwrap();
        board.request_cancel("local_mlx:ORG/A");
        assert!(board.begin_load(&["org/a"]).is_none());
        assert!(board.begin_load(&["alias"]).is_none());
        board.clear_cancel("org/a");
        assert!(board.is_cancelled(&["org/a"]));
        board.request_cancel("");
        let _second = board.begin_load(&["org/b"]).unwrap();
        assert!(board.is_cancelled(&["org/a"]));
        assert!(!board.is_cancelled(&["org/b"]));
        drop(active);
        let _retry = board.begin_load(&["org/a", "alias"]).unwrap();
        assert!(!board.is_cancelled(&["alias", "org/a"]));
    }

    #[test]
    fn cancellation_normalizes_provider_prefixes() {
        let board = DownloadBoard::default();
        assert!(!board.is_cancelled(&["org/model"]));
        board.request_cancel("local_mlx:Org/Model");
        assert!(board.is_cancelled(&["org/model"]));
        board.clear_cancel("local_mlx:Org/Model");
        assert!(!board.is_cancelled(&["org/model"]));
        board.record(Some("org/model"), &json!({"percent": 5}));
        assert_eq!(board.latest()["percent"], 5);
    }
}
