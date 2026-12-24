use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use lattice_base::runtime::lock;
use serde_json::{json, Map, Value};

use crate::audit_sqlite::{store_for, AuditStore};

const LOW_RISK_ACTIONS: [&str; 12] = [
    "audit_events_dropped",
    "chat_message",
    "document_upload",
    "file_read",
    "ipc_call",
    "local_inference",
    "login",
    "screen_capture",
    "tool_read",
    "ui_inspect",
    "user_login",
    "logout",
];

/// Whether losing an audit event is tolerable under load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditRisk {
    /// A0-A2: may be dropped under pressure, but the number of dropped events is recorded.
    Low,
    /// A3, A4, policy changes and revocations: the action must not proceed unrecorded.
    High,
}

impl AuditRisk {
    /// Classifies by action name. Names that are not known to be low risk count as high.
    pub fn of_action(action: &str) -> Self {
        if LOW_RISK_ACTIONS.contains(&action) {
            Self::Low
        } else {
            Self::High
        }
    }

    /// Classifies an event by its explicit `action_tier`, or by its action name without one.
    pub fn of_event(event: &Map<String, Value>) -> Self {
        let action = event
            .get("event_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        match event.get("action_tier").and_then(Value::as_str) {
            Some("A0" | "A1" | "A2") if !is_control_change(action) => Self::Low,
            Some(_) => Self::High,
            None => Self::of_action(action),
        }
    }
}

fn is_control_change(action: &str) -> bool {
    ["policy", "revoke", "revocation", "approval"]
        .iter()
        .any(|word| action.contains(word))
}

/// Why an audit event was refused. The audited action must not proceed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditSinkError {
    /// The queue is full and the event is high risk.
    AuditSinkFull {
        capacity: usize,
    },
    Closed,
    Store(String),
}

impl std::fmt::Display for AuditSinkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AuditSinkFull { capacity } => write!(
                formatter,
                "the audit queue is full ({capacity} events); the action was not recorded"
            ),
            Self::Closed => formatter.write_str("the audit sink is closed"),
            Self::Store(detail) => write!(formatter, "the audit event was not stored: {detail}"),
        }
    }
}

impl std::error::Error for AuditSinkError {}

/// What happened to an accepted event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditReceipt {
    /// The event is in the chain.
    Stored,
    /// A low-risk event is waiting to be written.
    Queued,
    /// A low-risk event was dropped and will be counted in the chain.
    Dropped,
}

type Ack = SyncSender<Result<(), String>>;

struct Message {
    event: Map<String, Value>,
    ack: Option<Ack>,
}

/// Bounded queue in front of the SQLite audit chain.
///
/// High-risk events return only once stored, and fail when the queue is full. Low-risk events
/// never block: when the queue is full they are dropped, and the count is appended to the chain
/// as an `audit_events_dropped` event.
pub struct QueuedAuditSink {
    sender: Mutex<Option<SyncSender<Message>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    dropped: Arc<AtomicU64>,
    failed: Arc<AtomicU64>,
    capacity: usize,
}

impl QueuedAuditSink {
    pub fn open(data_dir: &Path, capacity: usize) -> Result<Self, AuditSinkError> {
        Self::with_store(
            store_for(data_dir).map_err(AuditSinkError::Store)?,
            capacity,
        )
    }

    pub fn with_store(store: Arc<AuditStore>, capacity: usize) -> Result<Self, AuditSinkError> {
        let capacity = capacity.max(1);
        let (sender, receiver) = sync_channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        let failed = Arc::new(AtomicU64::new(0));
        let (worker_dropped, worker_failed) = (Arc::clone(&dropped), Arc::clone(&failed));
        let worker = std::thread::Builder::new()
            .name("lattice-audit-chain".into())
            .spawn(move || write_loop(&store, &receiver, &worker_dropped, &worker_failed))
            .map_err(|error| AuditSinkError::Store(error.to_string()))?;
        Ok(Self {
            sender: Mutex::new(Some(sender)),
            worker: Mutex::new(Some(worker)),
            dropped,
            failed,
            capacity,
        })
    }

    /// Records an event, classifying its risk from the event itself.
    pub fn try_record(&self, event: Map<String, Value>) -> Result<AuditReceipt, AuditSinkError> {
        let risk = AuditRisk::of_event(&event);
        self.try_record_as(event, risk)
    }

    pub fn try_record_as(
        &self,
        event: Map<String, Value>,
        risk: AuditRisk,
    ) -> Result<AuditReceipt, AuditSinkError> {
        let sender = lock(&self.sender).clone().ok_or(AuditSinkError::Closed)?;
        let (ack, stored) = match risk {
            AuditRisk::High => {
                let (ack, stored) = sync_channel(1);
                (Some(ack), Some(stored))
            }
            AuditRisk::Low => (None, None),
        };
        match sender.try_send(Message { event, ack }) {
            Ok(()) => {}
            Err(TrySendError::Disconnected(_)) => return Err(AuditSinkError::Closed),
            Err(TrySendError::Full(_)) if risk == AuditRisk::High => {
                return Err(AuditSinkError::AuditSinkFull {
                    capacity: self.capacity,
                })
            }
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::SeqCst);
                return Ok(AuditReceipt::Dropped);
            }
        }
        match stored {
            None => Ok(AuditReceipt::Queued),
            Some(stored) => stored
                .recv()
                .map_err(|_| AuditSinkError::Closed)?
                .map(|()| AuditReceipt::Stored)
                .map_err(AuditSinkError::Store),
        }
    }

    /// Low-risk events dropped since the last count was written to the chain.
    pub fn unrecorded_drops(&self) -> u64 {
        self.dropped.load(Ordering::SeqCst)
    }

    /// Queued low-risk events that the store rejected.
    pub fn write_failures(&self) -> u64 {
        self.failed.load(Ordering::SeqCst)
    }

    /// Writes everything still queued, including the drop count, and stops the writer.
    pub fn close(&self) {
        lock(&self.sender).take();
        if let Some(worker) = lock(&self.worker).take() {
            let _ = worker.join();
        }
    }
}

impl Drop for QueuedAuditSink {
    fn drop(&mut self) {
        self.close();
    }
}

fn write_loop(
    store: &AuditStore,
    receiver: &Receiver<Message>,
    dropped: &AtomicU64,
    failed: &AtomicU64,
) {
    while let Ok(Message { event, ack }) = receiver.recv() {
        record_drops(store, dropped);
        let outcome = store.record(&event);
        match ack {
            Some(ack) => {
                let _ = ack.send(outcome);
            }
            None if outcome.is_err() => {
                failed.fetch_add(1, Ordering::SeqCst);
            }
            None => {}
        }
    }
    record_drops(store, dropped);
}

fn record_drops(store: &AuditStore, dropped: &AtomicU64) {
    let count = dropped.swap(0, Ordering::SeqCst);
    if count == 0 {
        return;
    }
    let mut event = Map::new();
    event.insert(
        "event_id".into(),
        json!(format!("audit-drop-{}", crate::audit::event_nonce())),
    );
    event.insert("event_type".into(), json!("audit_events_dropped"));
    event.insert("timestamp".into(), json!(crate::audit::now_iso()));
    event.insert("dropped".into(), json!(count));
    if store.record(&event).is_err() {
        dropped.fetch_add(count, Ordering::SeqCst);
    }
}
