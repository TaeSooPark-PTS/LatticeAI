use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::eval::{TrajectoryEvent, TrajectoryRecord, TrajectorySink};
use lattice_harness_api::ids::RunId;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn sha256_hex(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in &digest[..] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String((*key).clone()).to_string());
                out.push(':');
                if let Some(inner) = map.get(key.as_str()) {
                    write_canonical(inner, out);
                }
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

impl KillSwitch for CancelToken {
    fn engaged(&self) -> bool {
        self.is_cancelled()
    }

    fn engage(&self, _reason: &str) {
        self.cancel();
    }

    fn reset(&self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

pub struct TrajectoryRecorder {
    run_id: RunId,
    sink: Option<Arc<dyn TrajectorySink>>,
    sequence: AtomicU64,
}

impl TrajectoryRecorder {
    pub fn new(run_id: RunId, sink: Option<Arc<dyn TrajectorySink>>) -> Self {
        Self {
            run_id,
            sink,
            sequence: AtomicU64::new(0),
        }
    }

    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    pub fn emit(&self, event: TrajectoryEvent) {
        if let Some(sink) = &self.sink {
            let sequence = self.sequence.fetch_add(1, Ordering::SeqCst);
            sink.record(TrajectoryRecord {
                run_id: self.run_id.clone(),
                sequence,
                at_ms: now_ms(),
                event,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_json_ignores_key_order() {
        let left = json!({"b": 1, "a": {"y": [1, 2], "x": null}});
        let right = json!({"a": {"x": null, "y": [1, 2]}, "b": 1});
        assert_eq!(canonical_json(&left), canonical_json(&right));
        assert_eq!(
            canonical_json(&left),
            "{\"a\":{\"x\":null,\"y\":[1,2]},\"b\":1}"
        );
    }

    #[test]
    fn digest_separates_parts() {
        assert_ne!(sha256_hex(&["ab", "c"]), sha256_hex(&["a", "bc"]));
        assert_eq!(sha256_hex(&["a"]).len(), 64);
    }

    #[test]
    fn cancel_token_is_a_kill_switch() {
        let token = CancelToken::new();
        assert!(!token.engaged());
        token.engage("test");
        assert!(token.is_cancelled());
        token.reset();
        assert!(!token.engaged());
    }
}
