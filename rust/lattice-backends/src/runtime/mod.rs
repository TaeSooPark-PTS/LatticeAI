pub mod catalog;
pub mod context_plan;
pub mod delegate;
pub mod discovery;
pub mod eye;
pub mod fit_api;
pub mod fit_launch;
pub mod fit_planner;
pub mod gateway_wire;
mod heal;
pub mod hf;
pub mod hf_fetch;
pub mod hf_gguf;
pub mod hw_measure;
pub mod image;
pub mod llama_server;
pub mod load;
mod local_hub;
pub mod mlx;
pub mod offline;
pub mod progress;
pub mod prompt;
pub mod providers;
pub mod registry;
pub mod remote;
pub mod servers;
pub mod view;

use std::path::PathBuf;
use std::sync::Arc;

use lattice_harness_api::model::SamplingParams;
use serde_json::{json, Value};

use mlx::{MlxClient, MlxPrompt};
use progress::DownloadBoard;
use prompt::{
    apply_prefix, apply_stop_strings, normalize_branding, system_for, BrandingNormalizer,
};
use registry::{LoadedModel, ModelRegistry};
use remote::{ChatTurn, WireMessage};
use servers::{HostFacts, ServerManager};

pub const EXTERNAL_MODEL_BLOCKED: &str =
    "The network policy does not permit this request to an external model.";

pub type SharedEnv = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
pub type UserKeys = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;
pub type ReadyProbe = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeError {
    pub status: u16,
    pub detail: Value,
}

/// Refuses a model that the signed policy of the organization does not list.
fn allowed_by_organization(model: &str) -> Result<(), RuntimeError> {
    if lattice_base::runtime::org_limits::current().allows_model(model) {
        return Ok(());
    }
    Err(refused_by_organization(model))
}

/// Refuses a model of another machine when the organization or the profile wants none.
fn cloud_allowed_by_organization(model: &str) -> Result<(), RuntimeError> {
    let limits = lattice_base::runtime::org_limits::current();
    if limits.cloud_models && limits.outside_network {
        return Ok(());
    }
    Err(refused_by_organization(model))
}

fn refused_by_organization(model: &str) -> RuntimeError {
    let model = model.split("::").next().unwrap_or(model);
    RuntimeError::structured(
        403,
        json!({
            "status": "refused",
            "capability": "model",
            "model": model,
            "reason": "Your organization's policy does not allow this model.",
        }),
    )
}

impl RuntimeError {
    pub fn new(status: u16, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: Value::String(detail.into()),
        }
    }

    pub fn structured(status: u16, detail: Value) -> Self {
        Self { status, detail }
    }

    pub fn message(&self) -> String {
        match &self.detail {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message())
    }
}

pub struct RuntimeConfig {
    pub home: PathBuf,
    pub scratch_dir: PathBuf,
    pub env: SharedEnv,
    pub host: HostFacts,
    pub mlx_ready: ReadyProbe,
    pub user_keys: Option<UserKeys>,
}

/// Whose request it is. A cached prompt is only ever continued for the same person in the same
/// workspace, so a request that doesn't say starts from nothing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Asker {
    pub workspace: String,
    #[serde(default)]
    pub person: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Generation {
    pub model_id: Option<String>,
    pub message: String,
    pub context: Option<String>,
    pub messages: Vec<WireMessage>,
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: Vec<String>,
    pub prefix: Option<String>,
    pub image_data: Option<String>,
    pub cite_sources: bool,
    pub document: bool,
    pub sampling: Option<SamplingParams>,
    pub context_in_turn: bool,
    pub asker: Option<Asker>,
    /// A GBNF grammar the answer has to follow, for engines that can hold a model to one.
    /// The others answer freely, so whoever asks still has to read the answer strictly.
    pub grammar: Option<String>,
}

impl Generation {
    pub fn chat(message: impl Into<String>) -> Self {
        Self {
            model_id: None,
            message: message.into(),
            context: None,
            messages: Vec::new(),
            max_tokens: 4096,
            temperature: 0.2,
            stop: Vec::new(),
            prefix: None,
            image_data: None,
            cite_sources: true,
            document: false,
            sampling: None,
            context_in_turn: false,
            asker: None,
            grammar: None,
        }
    }

    fn system(&self) -> String {
        if self.document {
            self.context.clone().unwrap_or_default()
        } else if self.context_in_turn {
            lattice_base::chat_layout::turn_system(self.cite_sources)
        } else {
            system_for(self.context.as_deref(), self.cite_sources)
        }
    }

    pub fn request_messages(&self) -> Vec<WireMessage> {
        let messages = self.wire_messages();
        if !messages.is_empty() {
            return messages;
        }
        vec![
            WireMessage {
                role: "system".into(),
                content: self.system(),
            },
            WireMessage {
                role: "user".into(),
                content: self.user_turn(),
            },
        ]
    }

    fn wire_messages(&self) -> Vec<WireMessage> {
        if !self.context_in_turn || self.document {
            return self.messages.clone();
        }
        let history: Vec<WireMessage> = self
            .messages
            .iter()
            .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
            .cloned()
            .collect();
        if history.is_empty() {
            return Vec::new();
        }
        let mut messages = Vec::with_capacity(history.len() + 2);
        messages.push(WireMessage {
            role: "system".into(),
            content: self.system(),
        });
        messages.extend(history);
        messages.push(WireMessage {
            role: "user".into(),
            content: self.user_turn(),
        });
        messages
    }

    fn user_turn(&self) -> String {
        if self.context_in_turn && !self.document {
            let context = normalize_branding(self.context.as_deref());
            lattice_base::chat_layout::compose_turn(&context, &self.message)
        } else {
            self.message.clone()
        }
    }

    fn stops(&self) -> Vec<String> {
        self.stop
            .iter()
            .filter(|stop| !stop.is_empty())
            .cloned()
            .collect()
    }
}

impl From<&Generation> for lattice_harness_api::exec::InferenceRequest {
    fn from(value: &Generation) -> Self {
        use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
        use lattice_harness_api::ids::ModelId;
        use lattice_harness_api::model::{
            ChatMessage, Role, SamplingIntent, SamplingParams, TaskClass,
        };

        let segment = |category, stability, role, text: String| PromptSegment {
            category,
            stability,
            message: ChatMessage::text(role, text),
        };
        let wire = value.wire_messages();
        let segments = if wire.is_empty() {
            vec![
                segment(
                    ContextCategory::SystemPolicy,
                    Stability::Static,
                    Role::System,
                    value.system(),
                ),
                segment(
                    ContextCategory::UserTurn,
                    Stability::Turn,
                    Role::User,
                    value.user_turn(),
                ),
            ]
        } else {
            let last = wire.len() - 1;
            wire.into_iter()
                .enumerate()
                .map(|(index, message)| {
                    let role = match message.role.as_str() {
                        "system" => Role::System,
                        "assistant" => Role::Assistant,
                        "tool" => Role::Tool,
                        _ => Role::User,
                    };
                    let (category, stability) = match role {
                        Role::System if index == 0 => {
                            (ContextCategory::SystemPolicy, Stability::Static)
                        }
                        Role::User if index == last => (ContextCategory::UserTurn, Stability::Turn),
                        _ => (ContextCategory::History, Stability::History),
                    };
                    segment(category, stability, role, message.content)
                })
                .collect()
        };
        let task = if value.cite_sources {
            TaskClass::GroundedAnswer
        } else {
            TaskClass::Chat
        };
        let stops = value.stops();
        let sampling = match &value.sampling {
            Some(params) => SamplingParams {
                temperature: value.temperature as f32,
                max_tokens: value.max_tokens,
                stop: stops.clone(),
                ..params.clone()
            },
            None => SamplingParams {
                temperature: value.temperature as f32,
                max_tokens: value.max_tokens,
                stop: stops.clone(),
                ..SamplingParams::default()
            },
        };
        let mut req = Self::new(task, segments);
        req.model = value
            .model_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .map(ModelId::new);
        req.max_tokens = value.max_tokens;
        req.stop = stops;
        req.prefill = value.prefix.clone().unwrap_or_default();
        req.sampling = SamplingIntent::Override(sampling);
        if let Some(grammar) = &value.grammar {
            req.constraint = lattice_harness_api::model::Constraint::Gbnf {
                grammar: grammar.clone(),
            };
        }
        req
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadedModelMetadata {
    pub model_digest: String,
    pub trained_context: u32,
    pub recommended_sampling: Option<SamplingParams>,
    pub chat_template: Option<String>,
}

pub struct ModelRuntime {
    config: RuntimeConfig,
    client: lattice_egress::Client,
    registry: ModelRegistry,
    servers: ServerManager,
    board: DownloadBoard,
    mlx: MlxClient,
    inference: std::sync::OnceLock<Arc<dyn lattice_harness_api::exec::InferencePort>>,
    inference_events: Arc<delegate::RecentInferenceEvents>,
    inference_runs: std::sync::atomic::AtomicU64,
    coverage: lattice_harness_api::coverage::GatewayCoverage,
    engine_ledger: std::sync::OnceLock<Arc<lattice_base::resource::MemoryLedger>>,
    resource_port: std::sync::OnceLock<Arc<dyn lattice_harness_api::exec::ResourcePort>>,
    cpu_governor: std::sync::OnceLock<Arc<lattice_base::resource::CpuGovernor>>,
    model_metadata: std::sync::Mutex<std::collections::BTreeMap<String, LoadedModelMetadata>>,
    healer: heal::Healer,
    replacements: [tokio::sync::Mutex<()>; 2],
    eye: eye::Eye,
    data_dir: PathBuf,
    discovery_cache: std::sync::Mutex<Option<discovery::DiscoverySnapshot>>,
    transition: local_hub::TransitionGate,
    residency: local_hub::ResidencyTracker,
}

pub const SINGLE_MODEL_SERVERS: [&str; 2] = ["llamacpp", "vllm"];

impl ModelRuntime {
    pub fn new(mut config: RuntimeConfig, client: lattice_egress::Client, mlx: MlxClient) -> Self {
        let explicit_max_local = (config.env)("LATTICEAI_MAX_LOCAL_MODELS")
            .and_then(|value| value.trim().parse::<usize>().ok());
        let max_local = explicit_max_local.unwrap_or(1);
        let data_dir = config
            .scratch_dir
            .parent()
            .map(std::path::Path::to_path_buf);
        let servers = ServerManager::new(client.clone())
            .with_log_dir(
                data_dir
                    .as_ref()
                    .map(|data| data.join("logs").join("engines")),
            )
            .with_runtime_dir(data_dir.as_ref().map(|data| data.join("runtime")));
        let published = servers.published();
        let base = Arc::clone(&config.env);
        config.env = Arc::new(move |name| published.get(name).or_else(|| base(name)));
        let resolved_data_dir = data_dir
            .clone()
            .unwrap_or_else(|| config.home.join(".ltcai"));
        Self {
            eye: eye::Eye::new(servers.clone(), eye::IDLE),
            servers,
            registry: ModelRegistry::new(max_local),
            board: DownloadBoard::default(),
            config,
            client,
            mlx,
            inference: std::sync::OnceLock::new(),
            inference_events: Arc::default(),
            inference_runs: std::sync::atomic::AtomicU64::new(0),
            coverage: lattice_harness_api::coverage::GatewayCoverage::default(),
            engine_ledger: Default::default(),
            resource_port: std::sync::OnceLock::new(),
            cpu_governor: std::sync::OnceLock::new(),
            model_metadata: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            healer: heal::Healer::default(),
            replacements: Default::default(),
            data_dir: resolved_data_dir,
            discovery_cache: std::sync::Mutex::new(None),
            transition: local_hub::TransitionGate::default(),
            residency: local_hub::ResidencyTracker::new(explicit_max_local),
        }
    }

    pub fn set_model_metadata(&self, key: &str, metadata: LoadedModelMetadata) {
        self.model_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.to_string(), metadata);
    }

    /// The live per-sequence capacity takes priority over a model's training limit.
    pub fn chat_context(&self, model_id: &str) -> (Option<usize>, Option<String>) {
        let Some((key, model)) = self.loaded(Some(model_id)) else {
            return (None, None);
        };
        let metadata = self.model_metadata(&key);
        let trained = metadata
            .as_ref()
            .map(|meta| meta.trained_context)
            .filter(|size| *size > 0);
        let live = match &model {
            #[cfg(unix)]
            LoadedModel::Native(engine) => Some(engine.context_window()),
            LoadedModel::Remote {
                provider, endpoint, ..
            } if endpoint.local_server && matches!(provider.as_str(), "ollama" | "lmstudio") => {
                Some(context_plan::planned_context(
                    provider,
                    self.host().ram_gb,
                    self.env(),
                ))
            }
            _ => None,
        };
        let window = live
            .into_iter()
            .chain(trained)
            .filter(|size| *size > 0)
            .min();
        (
            window.map(|size| size as usize),
            metadata
                .map(|meta| meta.model_digest)
                .filter(|s| !s.is_empty()),
        )
    }

    pub fn model_metadata(&self, key: &str) -> Option<LoadedModelMetadata> {
        let guard = self
            .model_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(meta) = guard.get(key) {
            return Some(meta.clone());
        }
        let scoped = format!("{key}::");
        guard
            .iter()
            .find(|(k, _)| k.starts_with(&scoped))
            .map(|(_, v)| v.clone())
    }

    /// See [`ServerManager::install_slot_keeper`].
    pub fn install_slot_keeper(
        &self,
        keeper: Arc<dyn lattice_base::resource::kv::SlotKeeper>,
    ) -> bool {
        self.servers.install_slot_keeper(keeper)
    }

    pub fn install_engine_ledger(&self, ledger: Arc<lattice_base::resource::MemoryLedger>) {
        self.eye.answer_to(&ledger);
        let _ = self.engine_ledger.set(ledger);
    }
    pub fn install_resource_port(
        &self,
        port: Arc<dyn lattice_harness_api::exec::ResourcePort>,
    ) -> bool {
        self.resource_port.set(port).is_ok()
    }
    pub fn install_cpu_governor(&self, governor: Arc<lattice_base::resource::CpuGovernor>) -> bool {
        self.cpu_governor.set(governor).is_ok()
    }

    pub fn cpu_governor(&self) -> Option<&Arc<lattice_base::resource::CpuGovernor>> {
        self.cpu_governor.get()
    }

    pub fn env(&self) -> &(dyn Fn(&str) -> Option<String> + Send + Sync) {
        self.config.env.as_ref()
    }

    pub fn registry(&self) -> &ModelRegistry {
        &self.registry
    }

    pub fn board(&self) -> &DownloadBoard {
        &self.board
    }

    pub fn servers(&self) -> &ServerManager {
        &self.servers
    }

    pub fn mlx(&self) -> &MlxClient {
        &self.mlx
    }

    pub fn host(&self) -> &HostFacts {
        &self.config.host
    }

    pub fn mlx_ready(&self) -> bool {
        (self.config.mlx_ready)()
    }

    pub fn current_model(&self) -> Option<String> {
        self.registry.current()
    }

    pub fn llm_ready(&self) -> bool {
        self.registry.current().is_some()
    }

    /// The model in use, when what it is asked stays on this device.
    pub fn model_on_this_device(&self) -> Option<String> {
        let (key, model) = self.registry.resolve(None).ok()??;
        model.answers_here().then_some(key)
    }

    /// Whether `model_id` is loaded and answers without leaving this device.
    pub fn is_on_this_device(&self, model_id: &str) -> bool {
        matches!(self.registry.resolve(Some(model_id)), Ok(Some((_, model))) if model.answers_here())
    }

    pub async fn unload(&self, model_id: &str) -> Value {
        self.unload_for(model_id, None).await
    }

    pub async fn unload_for(&self, model_id: &str, owner: Option<&str>) -> Value {
        self.unload_serialized(model_id, owner).await
    }

    pub(super) async fn release_model(&self, model_id: &str) -> Value {
        let global_key = (!model_id.contains("::")).then(|| format!("{model_id}::global"));
        {
            let mut meta = self
                .model_metadata
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            meta.remove(model_id);
            if let Some(ref key) = global_key {
                meta.remove(key);
            }
        }
        let mut process_released = false;
        let removed = self.registry.remove(model_id).or_else(|| {
            global_key
                .as_deref()
                .and_then(|key| self.registry.remove(key))
        });
        self.healer.forget(model_id);
        self.residency.forget(model_id);
        if let Some(key) = &global_key {
            self.healer.forget(key);
            self.residency.forget(key);
        }
        match removed {
            Some(LoadedModel::Mlx { model_id: id, .. }) => {
                process_released = self.mlx.available() && self.mlx.unload(&id).await.is_ok();
            }
            #[cfg(unix)]
            Some(LoadedModel::Native(engine)) => process_released = engine.shutdown().await,
            Some(LoadedModel::Remote {
                provider,
                model,
                endpoint,
            }) => {
                if provider == "ollama" && endpoint.is_on_this_machine() {
                    process_released = self.unload_ollama_remote(&endpoint.base_url, &model).await;
                } else {
                    process_released = self.release_single_model_server(&provider).await;
                }
            }
            None => {}
        }
        json!({"status": "ok", "unloaded": model_id, "process_released": process_released})
    }

    async fn release_single_model_server(&self, provider: &str) -> bool {
        if !SINGLE_MODEL_SERVERS.contains(&provider) {
            return false;
        }
        let prefix = format!("{provider}:");
        let still_used = self
            .registry
            .loaded_ids()
            .iter()
            .any(|id| id.starts_with(&prefix));
        if still_used {
            return false;
        }
        self.servers.release(provider).await.unwrap_or(false)
    }

    pub async fn unload_all(&self) {
        self.board.request_cancel("");
        self.transition.cancel_matching("");
        let _lifecycle = self.transition.lock().await;
        let _llama = self.replacements[0].lock().await;
        let _vllm = self.replacements[1].lock().await;
        self.model_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.healer.forget_all();
        self.residency.clear();
        let mut providers = Vec::new();
        for (_, model) in self.registry.clear() {
            match model {
                LoadedModel::Mlx { model_id, .. } => {
                    let _ = self.mlx.unload(&model_id).await;
                }
                #[cfg(unix)]
                LoadedModel::Native(engine) => {
                    engine.shutdown().await;
                }
                LoadedModel::Remote { provider, .. } => providers.push(provider),
            }
        }
        providers.sort();
        providers.dedup();
        for provider in providers {
            self.release_single_model_server(&provider).await;
        }
    }

    pub async fn forget_mlx_models(&self) {
        let keys: Vec<String> = self
            .registry
            .loaded_ids()
            .into_iter()
            .filter(|key| {
                matches!(
                    self.registry.resolve(Some(key)),
                    Ok(Some((_, LoadedModel::Mlx { .. })))
                )
            })
            .collect();
        let mut meta = self
            .model_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for key in keys {
            meta.remove(&key);
            self.residency.forget(&key);
            self.registry.remove(&key);
        }
    }

    fn resolve(
        &self,
        requested: Option<&str>,
    ) -> Result<Option<(String, LoadedModel)>, RuntimeError> {
        let found = self
            .registry
            .resolve(requested)
            .map_err(|error| RuntimeError::new(400, error.to_string()))?;
        if let Some((key, _)) = &found {
            allowed_by_organization(key)?;
        }
        Ok(found)
    }

    async fn resolve_generation(
        &self,
        request: &Generation,
        local_only: bool,
    ) -> Result<Option<(String, LoadedModel)>, RuntimeError> {
        self.heal(request.model_id.as_deref()).await?;
        let resolved = self.resolve(request.model_id.as_deref())?;
        if let Some((key, model)) = &resolved {
            if !model.answers_here() {
                if local_only {
                    return Err(RuntimeError::new(403, EXTERNAL_MODEL_BLOCKED));
                }
                cloud_allowed_by_organization(key)?;
            }
        }
        Ok(resolved)
    }

    fn mlx_prompt(model_id: &str, request: &Generation, image_path: Option<String>) -> MlxPrompt {
        MlxPrompt {
            model_id: model_id.to_string(),
            system: request.system(),
            message: request.user_turn(),
            messages: request.wire_messages(),
            prefix: request.prefix.clone().filter(|prefix| !prefix.is_empty()),
            max_tokens: request.max_tokens,
            temperature: request.temperature,
            stop: request.stops(),
            image_path,
            sampling: request.sampling.clone(),
        }
    }

    fn turn(request: &Generation) -> ChatTurn {
        ChatTurn {
            system: request.system(),
            message: request.user_turn(),
            messages: request.wire_messages(),
            prefix: request.prefix.clone(),
            max_tokens: request.max_tokens,
            temperature: request.temperature,
            stop: request.stops(),
            sampling: request.sampling.clone(),
            grammar: request.grammar.clone(),
        }
    }

    fn bound_image<'a>(model: &LoadedModel, request: &'a Generation) -> Option<&'a str> {
        if request.document || !matches!(model, LoadedModel::Mlx { .. }) {
            return None;
        }
        request
            .image_data
            .as_deref()
            .filter(|raw| !raw.trim().is_empty())
    }

    fn image(&self, request: &Generation) -> Option<image::PreparedImage> {
        let raw = request
            .image_data
            .as_deref()
            .filter(|raw| !raw.trim().is_empty())?;
        image::prepare_image(raw, &self.config.scratch_dir).ok()
    }

    pub async fn generate(&self, request: &Generation) -> Result<String, RuntimeError> {
        self.generate_within(request, None).await
    }

    pub async fn generate_within(
        &self,
        request: &Generation,
        scope: Option<&lattice_harness_api::exec::ExecContext>,
    ) -> Result<String, RuntimeError> {
        self.generate_checked(request, scope, false).await
    }

    pub async fn generate_checked(
        &self,
        request: &Generation,
        scope: Option<&lattice_harness_api::exec::ExecContext>,
        local_only: bool,
    ) -> Result<String, RuntimeError> {
        let Some((key, model)) = self.resolve_generation(request, local_only).await? else {
            return Ok(if request.document {
                "No model loaded."
            } else {
                "No model."
            }
            .to_string());
        };
        let _writing = self.eye.writing();
        let _decode_guard = self
            .cpu_governor
            .get()
            .map(|governor| governor.begin_interactive_decode());
        let stops = request.stops();
        self.record_call();
        let routed = match self.inference.get() {
            Some(port) => Some(
                self.generate_routed(
                    port,
                    &key,
                    request,
                    Self::bound_image(&model, request),
                    scope,
                )
                .await?,
            ),
            None => None,
        };
        let raw = match (routed, model) {
            (Some(text), _) => text,
            (None, model) => match model {
                #[cfg(unix)]
                LoadedModel::Native(engine) => engine.complete(Self::turn(request)).await?,
                LoadedModel::Remote {
                    provider,
                    model,
                    endpoint,
                } => {
                    let lease = self.slot(&endpoint, "").await;
                    let turn = Self::turn(request).for_provider(&provider);
                    let text = remote::complete(&self.client, &endpoint, &model, &turn, lease)
                        .await
                        .map_err(|detail| RuntimeError::new(500, detail))?;
                    apply_stop_strings(&text, &stops)
                }
                LoadedModel::Mlx { model_id, .. } => {
                    let image = if request.document {
                        None
                    } else {
                        self.image(request)
                    };
                    let prompt = Self::mlx_prompt(
                        &model_id,
                        request,
                        image
                            .as_ref()
                            .map(|image| image.path.to_string_lossy().into_owned()),
                    );
                    let text = self
                        .mlx
                        .generate(&prompt)
                        .await
                        .map_err(|detail| RuntimeError::new(503, detail))?;
                    drop(image);
                    apply_stop_strings(&text, &stops)
                }
            },
        };
        let text = normalize_branding(Some(&raw));
        Ok(if request.document {
            text
        } else {
            apply_prefix(request.prefix.as_deref(), &text)
        })
    }

    pub async fn stream(
        &self,
        request: &Generation,
        on_text: impl FnMut(String) -> bool,
    ) -> Result<(), RuntimeError> {
        self.stream_checked(request, false, on_text).await
    }

    pub async fn stream_checked(
        &self,
        request: &Generation,
        local_only: bool,
        mut on_text: impl FnMut(String) -> bool,
    ) -> Result<(), RuntimeError> {
        let Some((key, model)) = self.resolve_generation(request, local_only).await? else {
            on_text(
                if request.document {
                    "No model loaded."
                } else {
                    "No model."
                }
                .to_string(),
            );
            return Ok(());
        };
        let _writing = self.eye.writing();
        let _decode_guard = self
            .cpu_governor
            .get()
            .map(|governor| governor.begin_interactive_decode());
        let mut normalizer = BrandingNormalizer::new();
        let mut forward = |text: String| {
            let normalized = normalizer.push(&text);
            if normalized.is_empty() {
                true
            } else {
                on_text(normalized.into_owned())
            }
        };
        self.record_call();
        let outcome = if let Some(port) = self.inference.get() {
            let image = Self::bound_image(&model, request);
            self.stream_routed(port, &key, request, image, &mut forward)
                .await
        } else {
            match model {
                #[cfg(unix)]
                LoadedModel::Native(engine) => {
                    forward(engine.complete(Self::turn(request)).await?);
                    Ok(())
                }
                LoadedModel::Remote {
                    provider,
                    model,
                    endpoint,
                } => {
                    let turn = ChatTurn {
                        prefix: None,
                        stop: Vec::new(),
                        ..Self::turn(request)
                    }
                    .for_provider(&provider);
                    let lease = self.slot(&endpoint, "").await;
                    remote::stream(&self.client, &endpoint, &model, &turn, lease, &mut forward)
                        .await
                        .map_err(|detail| RuntimeError::new(500, detail))
                }
                LoadedModel::Mlx { model_id, .. } => {
                    let image = if request.document {
                        None
                    } else {
                        self.image(request)
                    };
                    let mut prompt = Self::mlx_prompt(
                        &model_id,
                        request,
                        image
                            .as_ref()
                            .map(|image| image.path.to_string_lossy().into_owned()),
                    );
                    prompt.prefix = None;
                    prompt.stop.clear();
                    let outcome = self
                        .mlx
                        .stream(&prompt, &mut forward)
                        .await
                        .map_err(|detail| RuntimeError::new(503, detail));
                    drop(image);
                    outcome
                }
            }
        };
        if outcome.is_ok() {
            let tail = normalizer.finish();
            if !tail.is_empty() {
                on_text(tail);
            }
        }
        outcome
    }

    pub async fn sysinfo(&self) -> Value {
        let mut payload = match self.mlx.sysinfo().await {
            Some(value) if value.is_object() => value,
            _ => json!({
                "mlx_available": false,
                "gpu_mem_gb": 0.0,
                "gpu_mem_pct": 0.0,
                "total_bytes": 0,
                "detail": if self.mlx.available() { "MLX memory probe failed" } else { mlx::MLX_OFF },
            }),
        };
        let local_model = self.model_on_this_device();
        payload["capabilities"] = json!({
            "llm_extraction_ready": lattice_extraction_enabled(self.env()) && local_model.is_some(),
            "local_model_id": local_model,
        });
        payload
    }

    pub async fn shutdown(&self) {
        self.unload_all().await;
        self.servers.stop_all().await;
    }
}

pub fn lattice_extraction_enabled(env: &(dyn Fn(&str) -> Option<String> + Send + Sync)) -> bool {
    lattice_knowledge::extract::llm::enabled(env("LATTICEAI_LLM_EXTRACTION").as_deref())
}

#[cfg(test)]
mod delegate_tests;
#[cfg(test)]
mod gateway_golden;
#[cfg(test)]
mod tests;
