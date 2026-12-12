use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use lattice_base::runtime::now_ms;
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::eval::{TrajectoryEvent, TrajectoryRecord, TrajectorySink};
use lattice_harness_api::ids::RunId;

#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
    wake: Arc<tokio::sync::Notify>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }

    pub async fn cancelled(&self) {
        let wake = self.wake.notified();
        if !self.is_cancelled() {
            wake.await;
        }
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
    use lattice_base::runtime::{canonical_json, sha256_hex};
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
