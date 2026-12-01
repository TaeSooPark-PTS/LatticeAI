use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_harness::runtime::lock;
use lattice_harness_api::ActionableError;
use lattice_rag::onnx::{ModelKind, SetupObserver, SetupPhase};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;

pub type AvailableSpace = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobSnapshot {
    pub name: String,
    pub kind: ModelKind,
    pub phase: SetupPhase,
    pub file: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub percent: u8,
    pub started_ms: u64,
    pub finished: bool,
    pub cancel_requested: bool,
    pub error: Option<ActionableError>,
    pub result: Option<Value>,
}

pub struct SetupJob {
    snapshot: Mutex<JobSnapshot>,
    per_file: Mutex<BTreeMap<String, u64>>,
    cancel: AtomicBool,
    done: watch::Sender<bool>,
    space: Option<AvailableSpace>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn percent(done: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    u8::try_from((done.min(total).saturating_mul(100)) / total).unwrap_or(100)
}

impl SetupJob {
    pub fn new(
        name: &str,
        kind: ModelKind,
        bytes_total: u64,
        space: Option<AvailableSpace>,
    ) -> Self {
        Self {
            snapshot: Mutex::new(JobSnapshot {
                name: name.to_string(),
                kind,
                phase: SetupPhase::Queued,
                file: None,
                bytes_done: 0,
                bytes_total,
                percent: 0,
                started_ms: now_ms(),
                finished: false,
                cancel_requested: false,
                error: None,
                result: None,
            }),
            per_file: Mutex::new(BTreeMap::new()),
            cancel: AtomicBool::new(false),
            done: watch::channel(false).0,
            space,
        }
    }

    pub fn snapshot(&self) -> JobSnapshot {
        lock(&self.snapshot).clone()
    }

    pub fn cancel(&self) -> bool {
        if lock(&self.snapshot).finished {
            return false;
        }
        self.cancel.store(true, Ordering::SeqCst);
        lock(&self.snapshot).cancel_requested = true;
        true
    }

    pub fn finish(&self, outcome: Result<Value, ActionableError>) {
        {
            let mut snapshot = lock(&self.snapshot);
            snapshot.finished = true;
            match outcome {
                Ok(result) => {
                    snapshot.phase = SetupPhase::Done;
                    snapshot.percent = 100;
                    snapshot.result = Some(result);
                }
                Err(error) => {
                    snapshot.phase =
                        if error.code == lattice_harness_api::ActionCode::DownloadCancelled {
                            SetupPhase::Cancelled
                        } else {
                            SetupPhase::Failed
                        };
                    snapshot.error = Some(error);
                }
            }
        }
        self.done.send_replace(true);
    }

    pub async fn wait(&self) -> JobSnapshot {
        let mut receiver = self.done.subscribe();
        let _ = receiver.wait_for(|done| *done).await;
        self.snapshot()
    }
}

impl SetupObserver for SetupJob {
    fn phase(&self, phase: SetupPhase, file: Option<&str>) {
        let mut snapshot = lock(&self.snapshot);
        if snapshot.finished || phase == SetupPhase::Done {
            return;
        }
        snapshot.phase = phase;
        if let Some(file) = file {
            snapshot.file = Some(file.to_string());
        }
    }

    fn bytes(&self, file: &str, done: u64, total: Option<u64>) {
        let sum = {
            let mut per_file = lock(&self.per_file);
            per_file.insert(file.to_string(), done);
            per_file
                .values()
                .fold(0_u64, |acc, value| acc.saturating_add(*value))
        };
        let mut snapshot = lock(&self.snapshot);
        if snapshot.bytes_total == 0 {
            snapshot.bytes_total = total.unwrap_or(0);
        }
        snapshot.bytes_done = sum;
        snapshot.percent = percent(sum, snapshot.bytes_total).min(99);
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn available_bytes(&self, dir: &Path) -> Option<u64> {
        match &self.space {
            Some(space) => space(dir),
            None => lattice_rag::onnx::NoopObserver.available_bytes(dir),
        }
    }
}

#[derive(Default)]
pub struct SetupJobs {
    jobs: Mutex<BTreeMap<String, Arc<SetupJob>>>,
    space: Mutex<Option<AvailableSpace>>,
}

impl SetupJobs {
    pub fn with_available_space(self, space: AvailableSpace) -> Self {
        *lock(&self.space) = Some(space);
        self
    }

    pub fn start_or_attach(
        &self,
        name: &str,
        kind: ModelKind,
        bytes_total: u64,
    ) -> (Arc<SetupJob>, bool) {
        let mut jobs = lock(&self.jobs);
        if let Some(existing) = jobs.get(name) {
            if !existing.snapshot().finished {
                return (Arc::clone(existing), false);
            }
        }
        let space = lock(&self.space).clone();
        let job = Arc::new(SetupJob::new(name, kind, bytes_total, space));
        jobs.insert(name.to_string(), Arc::clone(&job));
        (job, true)
    }

    pub fn get(&self, name: &str) -> Option<Arc<SetupJob>> {
        lock(&self.jobs).get(name).cloned()
    }

    pub fn snapshots(&self) -> Vec<JobSnapshot> {
        lock(&self.jobs)
            .values()
            .map(|job| job.snapshot())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::ActionCode;

    #[tokio::test]
    async fn concurrent_starts_attach_to_one_job_until_it_finishes() {
        let jobs = SetupJobs::default();
        let (first, created) = jobs.start_or_attach("m", ModelKind::Caption, 200);
        assert!(created);
        let (second, created) = jobs.start_or_attach("m", ModelKind::Caption, 200);
        assert!(!created);
        assert!(Arc::ptr_eq(&first, &second));
        first.phase(SetupPhase::Downloading, Some("model.onnx"));
        first.bytes("model.onnx", 50, Some(100));
        first.bytes("tokenizer.json", 50, Some(100));
        let snapshot = first.snapshot();
        assert_eq!((snapshot.bytes_done, snapshot.percent), (100, 50));
        assert_eq!(snapshot.file.as_deref(), Some("model.onnx"));
        let waiter = Arc::clone(&second);
        let handle = tokio::spawn(async move { waiter.wait().await });
        first.finish(Ok(serde_json::json!({"ok": true})));
        let finished = handle.await.expect("join");
        assert_eq!(finished.phase, SetupPhase::Done);
        assert_eq!(finished.percent, 100);
        assert!(!first.cancel());
        let (third, created) = jobs.start_or_attach("m", ModelKind::Caption, 200);
        assert!(created && !Arc::ptr_eq(&first, &third));
        assert_eq!(jobs.snapshots().len(), 1);
    }

    #[test]
    fn cancel_flags_the_observer_and_failures_record_their_action() {
        let jobs = SetupJobs::default().with_available_space(Arc::new(|_| Some(7)));
        let (job, _) = jobs.start_or_attach("g", ModelKind::ImageGen, 0);
        assert_eq!(job.available_bytes(Path::new("/")), Some(7));
        assert!(job.cancel());
        assert!(job.cancelled());
        assert!(job.snapshot().cancel_requested);
        job.finish(Err(ActionableError::new(ActionCode::DownloadCancelled)));
        assert_eq!(job.snapshot().phase, SetupPhase::Cancelled);
        let (other, _) = jobs.start_or_attach("h", ModelKind::ImageGen, 0);
        other.finish(Err(ActionableError::new(ActionCode::ChecksumMismatch)));
        assert_eq!(other.snapshot().phase, SetupPhase::Failed);
        assert!(jobs.get("h").is_some() && jobs.get("zzz").is_none());
        assert_eq!(percent(5, 0), 0);
    }
}
