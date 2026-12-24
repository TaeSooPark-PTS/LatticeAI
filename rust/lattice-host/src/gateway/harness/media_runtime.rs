use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use lattice_auth::{BackendDescriptor, ExecutionLocation};
use lattice_base::resource::slots::UnifiedMemorySlots;
use lattice_base::runtime::lock;
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::modality::{
    ImageCaptioner, ImageGenerator, Modality, ModalityState, ModalityStatus,
};
use lattice_harness_api::model::{SlotLease, SlotManager, SlotRequest};
use lattice_harness_api::{ActionCode, ActionableError, HarnessError, HarnessResult};
use lattice_rag::onnx::{
    caption_model_id, image_gen_model_id, models_root, read_active, read_manifest, ModelKind,
    OrtCaptioner, OrtImageGenerator,
};

use super::retrieval_models::{provider_preference, EnvReader, ONNX_PROVIDER_ENV};

pub type MediaResult<T> = Result<T, Box<ActionableError>>;

pub const MEDIA_PROVIDER_ENV: &str = "LATTICEAI_ONNX_MEDIA_PROVIDER";
pub const IMAGE_GENERATION_ENV: &str = "LATTICEAI_IMAGE_GENERATION";
pub const CAPTION_IDLE_TTL: Duration = Duration::from_secs(300);
pub const GENERATOR_IDLE_TTL: Duration = Duration::from_secs(60);

pub trait MediaLoader: Send + Sync {
    /// Where the models this loader opens run.
    fn location(&self) -> ExecutionLocation;
    fn installed(&self, kind: ModelKind) -> Option<(String, u64)>;
    fn load_captioner(&self) -> HarnessResult<Arc<dyn ImageCaptioner>>;
    fn load_generator(&self) -> HarnessResult<Arc<dyn ImageGenerator>>;
}

pub struct OnnxMediaLoader {
    data_dir: PathBuf,
    env: EnvReader,
}

impl OnnxMediaLoader {
    pub fn new(data_dir: &Path, env: EnvReader) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            env,
        }
    }

    fn preference(&self) -> lattice_rag::onnx::ProviderPreference {
        let media = (self.env)(MEDIA_PROVIDER_ENV).filter(|value| !value.trim().is_empty());
        provider_preference(media.or_else(|| (self.env)(ONNX_PROVIDER_ENV)).as_deref())
    }

    fn active(&self, kind: ModelKind) -> HarnessResult<PathBuf> {
        lattice_rag::onnx::active_dir(&self.data_dir, kind)
    }
}

impl MediaLoader for OnnxMediaLoader {
    fn location(&self) -> ExecutionLocation {
        ExecutionLocation::LocalOnly
    }

    fn installed(&self, kind: ModelKind) -> Option<(String, u64)> {
        let root = models_root(&self.data_dir);
        let name = read_active(&root).ok()?.get(kind)?.to_string();
        let dir = root.join(&name);
        let manifest = read_manifest(&dir).ok()?;
        (manifest.kind == kind).then(|| (name, manifest.total_bytes(&dir)))
    }

    fn load_captioner(&self) -> HarnessResult<Arc<dyn ImageCaptioner>> {
        let dir = self.active(ModelKind::Caption)?;
        Ok(Arc::new(OrtCaptioner::open(&dir, self.preference())?))
    }

    fn load_generator(&self) -> HarnessResult<Arc<dyn ImageGenerator>> {
        let dir = self.active(ModelKind::ImageGen)?;
        Ok(Arc::new(OrtImageGenerator::open(&dir, self.preference())?))
    }
}

struct Resident<T: ?Sized> {
    value: Arc<T>,
    model: ModelId,
    last_used: Instant,
    in_flight: u32,
}

pub struct MediaLease<T: ?Sized> {
    pub value: Arc<T>,
    pub model: ModelId,
    slot: SlotLease,
}

pub struct MediaRuntime {
    loader: Arc<dyn MediaLoader>,
    slots: Arc<UnifiedMemorySlots>,
    generation_enabled: bool,
    caption_ttl: Duration,
    generator_ttl: Duration,
    captioner: Arc<Mutex<Option<Resident<dyn ImageCaptioner>>>>,
    generator: Arc<Mutex<Option<Resident<dyn ImageGenerator>>>>,
    sweeper: Mutex<bool>,
    load_gate: tokio::sync::Mutex<()>,
    enabled: std::sync::atomic::AtomicBool,
}

fn estimate_mb(bytes: u64) -> u64 {
    (bytes.saturating_mul(5) / 4 / (1024 * 1024)).max(1)
}

fn model_error(kind: ModelKind) -> ActionableError {
    let code = match kind {
        ModelKind::Caption => ActionCode::CaptionModelUnavailable,
        _ => ActionCode::ImageGenModelUnavailable,
    };
    ActionableError::new(code)
}

pub fn generation_enabled(env: &EnvReader) -> bool {
    !matches!(
        env(IMAGE_GENERATION_ENV)
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("off") | Some("0") | Some("false") | Some("disabled")
    )
}

impl MediaRuntime {
    pub fn new(
        loader: Arc<dyn MediaLoader>,
        slots: Arc<UnifiedMemorySlots>,
        generation_enabled: bool,
    ) -> Self {
        Self {
            loader,
            slots,
            generation_enabled,
            caption_ttl: CAPTION_IDLE_TTL,
            generator_ttl: GENERATOR_IDLE_TTL,
            captioner: Arc::new(Mutex::new(None)),
            generator: Arc::new(Mutex::new(None)),
            sweeper: Mutex::new(false),
            load_gate: tokio::sync::Mutex::new(()),
            enabled: std::sync::atomic::AtomicBool::new(true),
        }
    }

    pub fn with_idle_ttl(mut self, caption: Duration, generator: Duration) -> Self {
        self.caption_ttl = caption;
        self.generator_ttl = generator;
        self
    }

    /// The installed media models and where they run.
    pub fn descriptors(&self) -> Vec<BackendDescriptor> {
        let installed = |kind| self.loader.installed(kind).map(|(name, _)| name);
        [
            installed(ModelKind::Caption).map(|name| caption_model_id(&name)),
            installed(ModelKind::ImageGen).map(|name| image_gen_model_id(&name)),
        ]
        .into_iter()
        .flatten()
        .map(|model| BackendDescriptor::new(model, self.loader.location()))
        .collect()
    }

    pub fn status(&self, modality: Modality) -> ModalityStatus {
        let (kind, model_id): (ModelKind, fn(&str) -> String) = match modality {
            Modality::ImageCaption => (ModelKind::Caption, caption_model_id),
            _ => (ModelKind::ImageGen, image_gen_model_id),
        };
        if modality == Modality::ImageGeneration && !self.generation_enabled {
            let mut status = ModalityStatus::new(modality, ModalityState::Disabled);
            status.detail = Some(format!("{IMAGE_GENERATION_ENV}=off"));
            return status;
        }
        let resident = match modality {
            Modality::ImageCaption => lock(&self.captioner)
                .as_ref()
                .map(|slot| slot.value.provider()),
            _ => lock(&self.generator)
                .as_ref()
                .map(|slot| slot.value.provider()),
        };
        match self.loader.installed(kind) {
            Some((name, _)) => {
                let mut status = ModalityStatus::new(
                    modality,
                    if resident.is_some() {
                        ModalityState::Ready
                    } else {
                        ModalityState::Installed
                    },
                );
                status.model_id = Some(model_id(&name));
                status.resident = resident.is_some();
                status.provider = resident;
                status
            }
            None => ModalityStatus::new(modality, ModalityState::NotInstalled),
        }
    }

    pub fn captioner(&self) -> Option<Arc<dyn ImageCaptioner>> {
        lock(&self.captioner)
            .as_ref()
            .map(|slot| Arc::clone(&slot.value))
    }

    pub fn generator(&self) -> Option<Arc<dyn ImageGenerator>> {
        lock(&self.generator)
            .as_ref()
            .map(|slot| Arc::clone(&slot.value))
    }

    async fn acquire_slot(&self, model: &ModelId, memory_mb: u64) -> MediaResult<SlotLease> {
        let request = SlotRequest {
            model: model.clone(),
            memory_mb,
            priority: 50,
            pinned: false,
        };
        match self.slots.acquire(request.clone()).await {
            Ok(lease) => Ok(lease),
            Err(HarnessError::BudgetExceeded { .. }) => {
                self.sweep(Instant::now() + Duration::from_secs(86_400));
                self.slots
                    .acquire(request)
                    .await
                    .map_err(|error| Box::new(ActionableError::from_harness(&error)))
            }
            Err(error) => Err(Box::new(ActionableError::from_harness(&error))),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
        if !enabled {
            self.unload_captioner_if_idle();
            self.unload_generator_if_idle();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn resident_models(&self) -> Vec<ModelId> {
        let mut out = Vec::new();
        if let Some(resident) = lock(&self.captioner).as_ref() {
            out.push(resident.model.clone());
        }
        if let Some(resident) = lock(&self.generator).as_ref() {
            out.push(resident.model.clone());
        }
        out
    }

    fn require_enabled(&self) -> MediaResult<()> {
        if self.is_enabled() {
            return Ok(());
        }
        Err(Box::new(
            ActionableError::new(ActionCode::PolicyDenied)
                .with_detail("the ort engine is off; turn it on in System → Engines"),
        ))
    }

    pub async fn acquire_captioner(
        self: &Arc<Self>,
    ) -> MediaResult<MediaLease<dyn ImageCaptioner>> {
        self.require_enabled()?;
        if let Some(lease) = self.reuse(&self.captioner).await {
            return lease;
        }
        let _gate = self.load_gate.lock().await;
        if let Some(lease) = self.reuse(&self.captioner).await {
            return lease;
        }
        let (name, bytes) = self
            .loader
            .installed(ModelKind::Caption)
            .ok_or_else(|| model_error(ModelKind::Caption))?;
        let model = ModelId::new(caption_model_id(&name));
        let slot = self.acquire_slot(&model, estimate_mb(bytes)).await?;
        let loader = Arc::clone(&self.loader);
        let loaded = tokio::task::spawn_blocking(move || loader.load_captioner())
            .await
            .map_err(|error| HarnessError::internal(format!("caption load task: {error}")))
            .and_then(|result| result);
        let value = self.install_or_release(loaded, &model, ModelKind::Caption)?;
        *lock(&self.captioner) = Some(Resident {
            value: Arc::clone(&value),
            model: model.clone(),
            last_used: Instant::now(),
            in_flight: 1,
        });
        self.register_releaser(&model, Arc::downgrade(&self.captioner));
        self.start_sweeper();
        Ok(MediaLease { value, model, slot })
    }

    pub async fn acquire_generator(
        self: &Arc<Self>,
    ) -> MediaResult<MediaLease<dyn ImageGenerator>> {
        self.require_enabled()?;
        if !self.generation_enabled {
            return Err(Box::new(
                ActionableError::new(ActionCode::PolicyDenied).with_detail(format!(
                    "image generation is turned off by {IMAGE_GENERATION_ENV}"
                )),
            ));
        }
        if let Some(lease) = self.reuse(&self.generator).await {
            return lease;
        }
        let _gate = self.load_gate.lock().await;
        if let Some(lease) = self.reuse(&self.generator).await {
            return lease;
        }
        let (name, bytes) = self
            .loader
            .installed(ModelKind::ImageGen)
            .ok_or_else(|| model_error(ModelKind::ImageGen))?;
        self.unload_captioner_if_idle();
        let model = ModelId::new(image_gen_model_id(&name));
        let slot = self.acquire_slot(&model, estimate_mb(bytes)).await?;
        let loader = Arc::clone(&self.loader);
        let loaded = tokio::task::spawn_blocking(move || loader.load_generator())
            .await
            .map_err(|error| HarnessError::internal(format!("generator load task: {error}")))
            .and_then(|result| result);
        let value = self.install_or_release(loaded, &model, ModelKind::ImageGen)?;
        *lock(&self.generator) = Some(Resident {
            value: Arc::clone(&value),
            model: model.clone(),
            last_used: Instant::now(),
            in_flight: 1,
        });
        self.register_releaser(&model, Arc::downgrade(&self.generator));
        self.start_sweeper();
        Ok(MediaLease { value, model, slot })
    }

    fn install_or_release<T: ?Sized>(
        &self,
        loaded: HarnessResult<Arc<T>>,
        model: &ModelId,
        kind: ModelKind,
    ) -> MediaResult<Arc<T>> {
        loaded.map_err(|error| {
            self.slots.cancel(model);
            Box::new(match error {
                HarnessError::Unsupported { .. } => {
                    model_error(kind).with_detail(error.to_string())
                }
                other => ActionableError::from_harness(&other),
            })
        })
    }

    async fn reuse<T: ?Sized>(
        &self,
        cache: &Mutex<Option<Resident<T>>>,
    ) -> Option<MediaResult<MediaLease<T>>> {
        let (value, model, memory_mb) = {
            let mut guard = lock(cache);
            let resident = guard.as_mut()?;
            resident.in_flight += 1;
            resident.last_used = Instant::now();
            (Arc::clone(&resident.value), resident.model.clone(), 1)
        };
        let result = self
            .slots
            .acquire(SlotRequest {
                model: model.clone(),
                memory_mb,
                priority: 50,
                pinned: false,
            })
            .await
            .map(|slot| MediaLease { value, model, slot })
            .map_err(|error| Box::new(ActionableError::from_harness(&error)));
        if result.is_err() {
            if let Some(resident) = lock(cache).as_mut() {
                resident.in_flight = resident.in_flight.saturating_sub(1);
            }
        }
        Some(result)
    }

    fn register_releaser<T: ?Sized + Send + Sync + 'static>(
        &self,
        model: &ModelId,
        cache: Weak<Mutex<Option<Resident<T>>>>,
    ) {
        self.slots.register_releaser(
            model.clone(),
            Arc::new(move || {
                if let Some(cache) = cache.upgrade() {
                    lock(&cache).take();
                }
            }),
        );
    }

    pub async fn release_captioner(&self, lease: MediaLease<dyn ImageCaptioner>) {
        Self::finish(&self.captioner, &lease.model);
        let _ = self.slots.release(lease.slot).await;
    }

    pub async fn release_generator(&self, lease: MediaLease<dyn ImageGenerator>) {
        Self::finish(&self.generator, &lease.model);
        let _ = self.slots.release(lease.slot).await;
    }

    fn finish<T: ?Sized>(cache: &Mutex<Option<Resident<T>>>, model: &ModelId) {
        if let Some(resident) = lock(cache).as_mut() {
            if &resident.model == model {
                resident.in_flight = resident.in_flight.saturating_sub(1);
                resident.last_used = Instant::now();
            }
        }
    }

    fn evict_if<T: ?Sized>(
        &self,
        cache: &Mutex<Option<Resident<T>>>,
        idle: impl Fn(&Resident<T>) -> bool,
    ) -> bool {
        let evicted = {
            let mut guard = lock(cache);
            match guard.as_ref() {
                Some(resident) if resident.in_flight == 0 && idle(resident) => guard.take(),
                _ => None,
            }
        };
        match evicted {
            Some(resident) => {
                let model = resident.model.clone();
                self.slots.retire(&model, move || drop(resident));
                true
            }
            None => false,
        }
    }

    pub fn unload_captioner_if_idle(&self) -> bool {
        self.evict_if(&self.captioner, |_| true)
    }

    pub fn unload_generator_if_idle(&self) -> bool {
        self.evict_if(&self.generator, |_| true)
    }

    pub fn relieve_pressure(&self) -> bool {
        let pressure = self.slots.pressure();
        let budget = pressure.total_mb.saturating_sub(pressure.reserved_mb);
        if budget == 0 || pressure.resident_mb.saturating_mul(4) <= budget.saturating_mul(3) {
            return false;
        }
        self.unload_generator_if_idle() | self.unload_captioner_if_idle()
    }

    pub fn sweep(&self, now: Instant) -> usize {
        let caption_ttl = self.caption_ttl;
        let generator_ttl = self.generator_ttl;
        let caption = self.evict_if(&self.captioner, |resident| {
            now.saturating_duration_since(resident.last_used) >= caption_ttl
        });
        let generator = self.evict_if(&self.generator, |resident| {
            now.saturating_duration_since(resident.last_used) >= generator_ttl
        });
        usize::from(caption) + usize::from(generator)
    }

    fn start_sweeper(self: &Arc<Self>) {
        let mut started = lock(&self.sweeper);
        if *started {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        *started = true;
        let weak = Arc::downgrade(self);
        let period = self
            .caption_ttl
            .min(self.generator_ttl)
            .max(Duration::from_secs(2))
            / 2;
        handle.spawn(async move {
            loop {
                tokio::time::sleep(period).await;
                let Some(runtime) = weak.upgrade() else {
                    return;
                };
                runtime.sweep(Instant::now());
            }
        });
    }
}

pub fn verify_caption(text: &str) -> Vec<String> {
    let mut reasons = Vec::new();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        reasons.push("caption is empty".to_string());
    }
    if trimmed.chars().count() > 500 {
        reasons.push("caption is longer than 500 characters".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        reasons.push("caption contains control characters".to_string());
    }
    if !trimmed.is_empty() && !trimmed.chars().any(char::is_alphanumeric) {
        reasons.push("caption has no words".to_string());
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() >= 6 {
        let most = words
            .iter()
            .map(|word| words.iter().filter(|other| *other == word).count())
            .max()
            .unwrap_or(0);
        if most * 5 > words.len() * 3 {
            reasons.push("caption repeats one word".to_string());
        }
    }
    reasons
}

pub fn verify_image(png: &[u8], width: u32, height: u32) -> Vec<String> {
    lattice_rag::onnx::generate::verify_png(png, width, height)
}
