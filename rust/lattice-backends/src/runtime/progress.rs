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

impl DownloadBoard {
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
        state
            .cancelled
            .insert(if key.is_empty() { "*".into() } else { key });
        state.cancelled.insert(model_id.trim().to_ascii_lowercase());
    }

    pub fn clear_cancel(&self, model_id: &str) {
        let mut state = self.lock();
        state.cancelled.remove(&cancel_key(model_id));
        state
            .cancelled
            .remove(&model_id.trim().to_ascii_lowercase());
        state.cancelled.remove("*");
    }

    pub fn is_cancelled(&self, candidates: &[&str]) -> bool {
        let state = self.lock();
        if state.cancelled.contains("*") {
            return true;
        }
        candidates.iter().any(|item| {
            !item.trim().is_empty()
                && (state.cancelled.contains(&item.trim().to_ascii_lowercase())
                    || state.cancelled.contains(&cancel_key(item)))
        })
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
