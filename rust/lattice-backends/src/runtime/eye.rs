//! A small vision model on this device that reads a picture when its text says too little.
//!
//! It is one of the models that were installed already, with a server of its own next to the
//! chat model. It takes one picture a second at most, waits while the chat model writes, starts
//! only when the memory holds both and is gone again after a quiet while or when memory is short.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use lattice_base::resource::{
    tasks, Admission, CompanionBudgetV2, ConsumerClass, LedgerReservation, MemoryConsumer,
    MemoryLedger, PressureLevel, ResourceVector, WorkClass,
};
use lattice_harness_api::exec::Priority;
use tokio::sync::{watch, Mutex};
use tokio::time::Instant;

use super::hf::hf_models_root;
use super::hf_gguf::select_gguf_bundle_for_budget;
use super::providers::Endpoint;
use super::remote::{self, ChatTurn};
use super::servers::eye::{EyeLaunch, LABEL};
use super::servers::ServerManager;
use super::ModelRuntime;

const MIB: u64 = 1024 * 1024;
/// Weights and projector together. A larger model belongs in the chat, not beside it.
const MOST_WEIGHTS: u64 = 4_096 * MIB;
/// What the context and the picture take beside the weights.
const WORKING_ROOM: u64 = 512 * MIB;
/// What stays free for everything else on this device.
const RESERVE: u64 = 1_024 * MIB;
const BETWEEN_PICTURES: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_LOOK: Duration = Duration::from_secs(90);
pub(super) const IDLE: Duration = Duration::from_secs(120);

/// Why a picture was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blind {
    /// No small vision model is installed, or nothing can run it.
    Missing,
    /// The memory does not hold it beside what is loaded. How many bytes are missing.
    Memory(u64),
    /// The chat model kept writing.
    Busy,
    Broken(String),
}

/// An installed model that can look at pictures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EyeModel {
    pub folder: PathBuf,
    pub weights: PathBuf,
    pub projector: PathBuf,
    pub bytes: u64,
}

fn size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| meta.len())
}

/// The smallest installed model with a projector. Nothing is fetched for it.
pub fn installed_eye(home: &Path) -> Option<EyeModel> {
    std::fs::read_dir(hf_models_root(home))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let folder = entry.path();
            let found = select_gguf_bundle_for_budget(&folder, 0)?;
            let projector = found.mmproj?;
            Some(EyeModel {
                bytes: size(&found.primary).saturating_add(size(&projector)),
                weights: found.primary,
                projector,
                folder,
            })
        })
        .filter(|model| model.bytes <= MOST_WEIGHTS)
        .min_by(|a, b| (a.bytes, &a.folder).cmp(&(b.bytes, &b.folder)))
}

struct Serving {
    endpoint: Endpoint,
    model: String,
    _held: Option<LedgerReservation>,
}

#[derive(Default)]
struct Work {
    serving: Option<Serving>,
    looked: Option<Instant>,
    /// Whether something already waits to close it.
    tended: bool,
}

struct Inner {
    servers: ServerManager,
    work: Mutex<Work>,
    writing: watch::Sender<usize>,
    resident: AtomicU64,
    idle: Duration,
    available: StdMutex<Arc<dyn Fn() -> Option<u64> + Send + Sync>>,
}

/// The chat model writes for as long as this lives.
pub struct Writing(Arc<Inner>);

impl Drop for Writing {
    fn drop(&mut self) {
        self.0
            .writing
            .send_modify(|count| *count = count.saturating_sub(1));
    }
}

#[derive(Clone)]
pub struct Eye(Arc<Inner>);

impl MemoryConsumer for Inner {
    fn name(&self) -> &'static str {
        "screen_eye"
    }

    fn class(&self) -> ConsumerClass {
        ConsumerClass::DraftModel
    }

    fn resident_bytes(&self) -> u64 {
        self.resident.load(Ordering::Acquire)
    }

    fn reclaimable_bytes(&self) -> u64 {
        self.resident_bytes()
    }

    fn reclaim(&self, target: u64, level: PressureLevel) -> u64 {
        if level < PressureLevel::L2Warning || target == 0 || !self.servers.end_at_once(LABEL) {
            return 0;
        }
        self.resident.swap(0, Ordering::AcqRel)
    }
}

impl Inner {
    async fn close(&self, work: &mut Work) {
        work.serving = None;
        self.servers.stop(LABEL).await;
        self.resident.store(0, Ordering::Release);
    }

    /// Waits until the chat model has nothing to write.
    async fn quiet(&self, until: Instant) -> Result<(), Blind> {
        let quiet = tokio::time::timeout_at(until, self.turns(|count| count == 0)).await;
        quiet.map_err(|_| Blind::Busy)
    }

    /// Waits until as many writers are there as `enough` wants.
    async fn turns(&self, enough: impl Fn(usize) -> bool) {
        // WHY: the sender lives in `self`, so the wait cannot end for another reason.
        let _ = self
            .writing
            .subscribe()
            .wait_for(|count| enough(*count))
            .await
            .is_ok();
    }

    /// Holds `bytes` for the model, or tells how much is missing.
    fn admit(
        &self,
        bytes: u64,
        ledger: Option<&MemoryLedger>,
    ) -> Result<Option<LedgerReservation>, Blind> {
        let read = Arc::clone(&lattice_base::runtime::lock(&self.available));
        let free = read().unwrap_or_default();
        let mut budget =
            CompanionBudgetV2::new(ResourceVector::ram(free), ResourceVector::ram(RESERVE));
        budget
            .admit(LABEL, ResourceVector::ram(bytes))
            .map_err(|missing| Blind::Memory(missing.total()))?;
        match ledger
            .map(|ledger| ledger.reserve(ConsumerClass::DraftModel, bytes, Priority::Interactive))
        {
            Some(Admission::Denied { shortfall, .. }) => Err(Blind::Memory(shortfall)),
            Some(
                Admission::Granted(held)
                | Admission::GrantedAfterReclaim {
                    reservation: held, ..
                },
            ) => Ok(Some(held)),
            None => Ok(None),
        }
    }
}

impl Eye {
    pub(super) fn new(servers: ServerManager, idle: Duration) -> Self {
        Self(Arc::new(Inner {
            servers,
            work: Mutex::default(),
            writing: watch::Sender::new(0),
            resident: AtomicU64::new(0),
            idle,
            available: StdMutex::new(Arc::new(|| lattice_sys::memory().available)),
        }))
    }

    /// Lets the model go when the memory of this device gets short.
    pub(super) fn answer_to(&self, ledger: &MemoryLedger) {
        let consumer: Arc<dyn MemoryConsumer> = self.0.clone();
        ledger.register(&consumer);
    }

    /// Notes that the chat model writes. Whoever looks at a picture then stops and waits.
    pub(super) fn writing(&self) -> Writing {
        self.0.writing.send_modify(|count| *count += 1);
        Writing(Arc::clone(&self.0))
    }

    /// Reads how much memory is free from somewhere else.
    pub fn measure_with(&self, available: Arc<dyn Fn() -> Option<u64> + Send + Sync>) {
        *lattice_base::runtime::lock(&self.0.available) = available;
    }

    pub async fn is_open(&self) -> bool {
        self.0.servers.running(LABEL).await.is_some()
    }

    /// Ends the server once nobody looked for `idle`.
    fn close_when_idle(&self, idle: Duration) {
        let inner = Arc::clone(&self.0);
        tasks::spawn_service("runtime.eye_idle", WorkClass::Maintenance, async move {
            loop {
                let looked = inner.work.lock().await.looked;
                tokio::time::sleep_until(looked.unwrap_or_else(Instant::now) + idle).await;
                let mut work = inner.work.lock().await;
                if work.looked == looked {
                    work.tended = false;
                    inner.close(&mut work).await;
                    return;
                }
            }
        });
    }
}

impl ModelRuntime {
    pub fn eye(&self) -> &Eye {
        &self.eye
    }

    /// Whether a small vision model is installed that `look_at` can start.
    pub fn has_eye(&self) -> bool {
        installed_eye(&self.config.home).is_some()
    }

    async fn open_eye(&self, work: &mut Work) -> Result<(), Blind> {
        let inner = &self.eye.0;
        if work.serving.is_some() && inner.servers.running(LABEL).await.is_some() {
            return Ok(());
        }
        inner.close(work).await;
        let home = self.config.home.clone();
        let model = tokio::task::spawn_blocking(move || installed_eye(&home))
            .await
            .map_err(|error| Blind::Broken(error.to_string()))?
            .ok_or(Blind::Missing)?;
        let bytes = model.bytes.saturating_add(WORKING_ROOM);
        let held = inner.admit(bytes, self.engine_ledger.get().map(AsRef::as_ref))?;
        let launch = inner
            .servers
            .ensure_eye(&self.binaries(), &model)
            .await
            .map_err(|error| Blind::Broken(error.detail))?;
        let Some(EyeLaunch { base_url, key }) = launch else {
            return Err(Blind::Missing);
        };
        inner.resident.store(bytes, Ordering::Release);
        work.serving = Some(Serving {
            endpoint: Endpoint {
                provider: "llamacpp".into(),
                base_url,
                api_key: Some(key),
                local_server: true,
            },
            model: LABEL.into(),
            _held: held,
        });
        work.looked = Some(Instant::now());
        if !std::mem::replace(&mut work.tended, true) {
            self.eye.close_when_idle(inner.idle);
        }
        Ok(())
    }

    /// What a small vision model on this device says about `picture`, a PNG in base64.
    ///
    /// The picture goes to the server through memory only and is written nowhere.
    pub async fn look_at(
        &self,
        picture: &str,
        rules: &str,
        question: &str,
        max_tokens: u32,
    ) -> Result<String, Blind> {
        let inner = &self.eye.0;
        let until = Instant::now() + LONGEST_WAIT;
        let mut work = tokio::time::timeout_at(until, inner.work.lock())
            .await
            .map_err(|_| Blind::Busy)?;
        if let Some(looked) = work.looked {
            tokio::time::sleep_until(looked + BETWEEN_PICTURES).await;
        }
        inner.quiet(until).await?;
        self.open_eye(&mut work).await?;
        let turn = ChatTurn {
            system: rules.into(),
            message: question.into(),
            messages: Vec::new(),
            prefix: None,
            max_tokens,
            temperature: 0.0,
            stop: Vec::new(),
            sampling: None,
            grammar: None,
        };
        let picture = format!("data:image/png;base64,{picture}");
        let until = Instant::now() + LONGEST_LOOK;
        let answer = loop {
            inner.quiet(until).await?;
            work.looked = Some(Instant::now());
            let Some(serving) = &work.serving else {
                return Err(Blind::Missing);
            };
            // WHY: leaving the request makes the server stop, so the chat model has the device.
            tokio::select! {
                biased;
                () = inner.turns(|count| count > 0) => {
                    tokio::time::sleep(BETWEEN_PICTURES).await;
                }
                answer = remote::look(
                    &self.client, &serving.endpoint, &serving.model, &turn, &picture,
                ) => break answer,
                () = tokio::time::sleep_until(until) => return Err(Blind::Busy),
            }
        };
        work.looked = Some(Instant::now());
        match answer {
            Ok(text) => Ok(text.trim().to_string()),
            Err(error) => {
                inner.close(&mut work).await;
                Err(Blind::Broken(error))
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "eye_tests.rs"]
mod tests;
