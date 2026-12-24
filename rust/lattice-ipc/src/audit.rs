use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use lattice_base::runtime::lock;
use lattice_harness_api::security::{AuditEvent, AuditSink};
use lattice_harness_api::{HarnessError, HarnessResult};

use lattice_ipc_proto::fsutil::{
    ensure_private_dir, open_private_append, storage, PRIVATE_DIR_MODE,
};

pub const AUDIT_FILE: &str = "audit.jsonl";
pub const DEFAULT_AUDIT_CAPACITY: usize = 4096;

enum Message {
    Event(Box<AuditEvent>),
    Stored(Box<AuditEvent>, SyncSender<std::io::Result<()>>),
    Flush(SyncSender<()>),
}

pub struct JsonlAuditSink {
    path: PathBuf,
    sender: Mutex<Option<SyncSender<Message>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    dropped: Arc<AtomicU64>,
    failed: Arc<AtomicU64>,
}

impl JsonlAuditSink {
    pub fn open(dir: &Path) -> HarnessResult<Self> {
        Self::with_capacity(dir, DEFAULT_AUDIT_CAPACITY)
    }

    pub fn with_capacity(dir: &Path, capacity: usize) -> HarnessResult<Self> {
        ensure_private_dir(dir, PRIVATE_DIR_MODE, lattice_ipc_proto::current_uid())?;
        let path = dir.join(AUDIT_FILE);
        let file = open_private_append(&path)
            .map_err(|error| storage(&format!("open {}", path.display()), error))?;
        let (sender, receiver) = sync_channel(capacity.max(1));
        let failed = Arc::new(AtomicU64::new(0));
        let worker_failed = failed.clone();
        let worker = std::thread::Builder::new()
            .name("lattice-audit".into())
            .spawn(move || write_loop(file, receiver, worker_failed))
            .map_err(|error| HarnessError::internal(format!("audit writer thread: {error}")))?;
        Ok(Self {
            path,
            sender: Mutex::new(Some(sender)),
            worker: Mutex::new(Some(worker)),
            dropped: Arc::new(AtomicU64::new(0)),
            failed,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::SeqCst)
    }

    pub fn write_failures(&self) -> u64 {
        self.failed.load(Ordering::SeqCst)
    }

    pub fn flush(&self) -> HarnessResult<()> {
        let sender = lock(&self.sender)
            .clone()
            .ok_or_else(|| HarnessError::Storage {
                detail: "audit sink is closed".into(),
            })?;
        let (done, wait) = sync_channel(1);
        sender
            .send(Message::Flush(done))
            .map_err(|_| HarnessError::Storage {
                detail: "audit writer stopped".into(),
            })?;
        wait.recv().map_err(|_| HarnessError::Storage {
            detail: "audit writer stopped before flushing".into(),
        })
    }

    pub fn close(&self) {
        lock(&self.sender).take();
        if let Some(worker) = lock(&self.worker).take() {
            let _ = worker.join();
        }
    }
}

impl AuditSink for JsonlAuditSink {
    fn record(&self, event: AuditEvent) {
        let sender = lock(&self.sender).clone();
        let Some(sender) = sender else {
            self.dropped.fetch_add(1, Ordering::SeqCst);
            return;
        };
        match sender.try_send(Message::Event(Box::new(event))) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    fn record_before_action(&self, event: AuditEvent) -> HarnessResult<()> {
        let refused = |detail: &str| HarnessError::Storage {
            detail: format!("{detail}; the action was not run"),
        };
        let sender = lock(&self.sender)
            .clone()
            .ok_or_else(|| refused("the audit log is closed"))?;
        let (done, stored) = sync_channel(1);
        sender
            .try_send(Message::Stored(Box::new(event), done))
            .map_err(|error| match error {
                TrySendError::Full(_) => refused("the audit queue is full"),
                TrySendError::Disconnected(_) => refused("the audit writer stopped"),
            })?;
        stored
            .recv()
            .map_err(|_| refused("the audit writer stopped"))?
            .map_err(|error| refused(&format!("the audit event was not stored ({error})")))
    }
}

fn append(writer: &mut BufWriter<File>, event: &AuditEvent) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(event).map_err(std::io::Error::other)?;
    line.push(b'\n');
    writer.write_all(&line)
}

impl Drop for JsonlAuditSink {
    fn drop(&mut self) {
        self.close();
    }
}

fn write_loop(file: File, receiver: Receiver<Message>, failed: Arc<AtomicU64>) {
    let mut writer = BufWriter::new(file);
    while let Ok(message) = receiver.recv() {
        match message {
            Message::Event(event) => {
                if append(&mut writer, &event).is_err() {
                    failed.fetch_add(1, Ordering::SeqCst);
                }
                if writer.flush().is_err() {
                    failed.fetch_add(1, Ordering::SeqCst);
                }
            }
            Message::Stored(event, done) => {
                let stored = append(&mut writer, &event)
                    .and_then(|()| writer.flush())
                    .and_then(|()| writer.get_ref().sync_data());
                if stored.is_err() {
                    failed.fetch_add(1, Ordering::SeqCst);
                }
                let _ = done.send(stored);
            }
            Message::Flush(done) => {
                if writer
                    .flush()
                    .and_then(|_| writer.get_ref().sync_data())
                    .is_err()
                {
                    failed.fetch_add(1, Ordering::SeqCst);
                }
                let _ = done.send(());
            }
        }
    }
    let _ = writer.flush();
}
