pub mod catalog;
pub mod context_plan;
pub mod fit_planner;
pub mod hf;
pub mod hf_fetch;
pub mod image;
pub mod llama_server;
pub mod load;
pub mod manifest;
pub mod mlx;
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

pub type SharedEnv = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
pub type UserKeys = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;
pub type ReadyProbe = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeError {
    pub status: u16,
    pub detail: Value,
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
        }
    }

    fn system(&self) -> String {
        if self.document {
            self.context.clone().unwrap_or_default()
        } else if self.context_in_turn {
            lattice_core::chat_layout::turn_system(self.cite_sources)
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
        let mut messages = Vec::with_capacity(self.messages.len() + 2);
        messages.push(WireMessage {
            role: "system".into(),
            content: self.system(),
        });
        messages.extend(
            self.messages
                .iter()
                .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
                .cloned(),
        );
        messages.push(WireMessage {
            role: "user".into(),
            content: self.user_turn(),
        });
        messages
    }

    fn user_turn(&self) -> String {
        if self.context_in_turn && !self.document {
            let context = normalize_branding(self.context.as_deref());
            lattice_core::chat_layout::compose_turn(&context, &self.message)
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

        let mut segments = Vec::new();
        let system = value.system();
        if !system.is_empty() {
            segments.push(PromptSegment {
                category: ContextCategory::SystemPolicy,
                stability: Stability::Static,
                message: ChatMessage::text(Role::System, system),
            });
        }
        if !value.messages.is_empty() {
            for wire in &value.messages {
                let role = match wire.role.as_str() {
                    "system" => Role::System,
                    "assistant" => Role::Assistant,
                    "tool" => Role::Tool,
                    _ => Role::User,
                };
                if role == Role::System {
                    continue;
                }
                segments.push(PromptSegment {
                    category: ContextCategory::History,
                    stability: Stability::History,
                    message: ChatMessage::text(role, wire.content.clone()),
                });
            }
        }
        if !value.message.is_empty() || value.messages.is_empty() {
            segments.push(PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, value.user_turn()),
            });
        }
        let task = if value.cite_sources {
            TaskClass::GroundedAnswer
        } else {
            TaskClass::Chat
        };
        let stops = value.stops();
        let sampling = match &value.sampling {
            Some(params) => SamplingIntent::Override(params.clone()),
            None => SamplingIntent::Override(SamplingParams {
                temperature: value.temperature as f32,
                max_tokens: value.max_tokens,
                stop: stops.clone(),
                ..SamplingParams::default()
            }),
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
        req.sampling = sampling;
        req
    }
}

pub struct ModelRuntime {
    config: RuntimeConfig,
    client: reqwest::Client,
    registry: ModelRegistry,
    servers: ServerManager,
    board: DownloadBoard,
    mlx: MlxClient,
}

pub const SINGLE_MODEL_SERVERS: [&str; 2] = ["llamacpp", "vllm"];

impl ModelRuntime {
    pub fn new(mut config: RuntimeConfig, client: reqwest::Client, mlx: MlxClient) -> Self {
        let max_local = (config.env)("LATTICEAI_MAX_LOCAL_MODELS")
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(1);
        let servers = ServerManager::new(client.clone()).with_log_dir(
            config
                .scratch_dir
                .parent()
                .map(|data| data.join("logs").join("engines")),
        );
        let published = servers.published();
        let base = Arc::clone(&config.env);
        config.env = Arc::new(move |name| published.get(name).or_else(|| base(name)));
        Self {
            servers,
            registry: ModelRegistry::new(max_local),
            board: DownloadBoard::default(),
            config,
            client,
            mlx,
        }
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

    pub async fn unload(&self, model_id: &str) -> Value {
        self.board.request_cancel(model_id);
        let mut process_released = false;
        match self.registry.remove(model_id) {
            Some(LoadedModel::Mlx { model_id: id, .. }) => {
                let _ = self.mlx.unload(&id).await;
            }
            Some(LoadedModel::Remote { provider, .. }) => {
                process_released = self.release_single_model_server(&provider).await;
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
        let mut providers = Vec::new();
        for (_, model) in self.registry.clear() {
            match model {
                LoadedModel::Mlx { model_id, .. } => {
                    let _ = self.mlx.unload(&model_id).await;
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
        for key in keys {
            self.registry.remove(&key);
        }
    }

    fn resolve(
        &self,
        requested: Option<&str>,
    ) -> Result<Option<(String, LoadedModel)>, RuntimeError> {
        self.registry
            .resolve(requested)
            .map_err(|error| RuntimeError::new(400, error.to_string()))
    }

    fn mlx_prompt(
        &self,
        model_id: &str,
        request: &Generation,
        image_path: Option<String>,
    ) -> MlxPrompt {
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
        }
    }

    fn image(&self, request: &Generation) -> Option<image::PreparedImage> {
        let raw = request
            .image_data
            .as_deref()
            .filter(|raw| !raw.trim().is_empty())?;
        image::prepare_image(raw, &self.config.scratch_dir).ok()
    }

    pub async fn generate(&self, request: &Generation) -> Result<String, RuntimeError> {
        let Some((_, model)) = self.resolve(request.model_id.as_deref())? else {
            return Ok(if request.document {
                "No model loaded."
            } else {
                "No model."
            }
            .to_string());
        };
        let stops = request.stops();
        let raw = match model {
            LoadedModel::Remote {
                model, endpoint, ..
            } => {
                let text = remote::complete(&self.client, &endpoint, &model, &Self::turn(request))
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
                let prompt = self.mlx_prompt(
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
        mut on_text: impl FnMut(String) -> bool,
    ) -> Result<(), RuntimeError> {
        let Some((_, model)) = self.resolve(request.model_id.as_deref())? else {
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
        let mut normalizer = BrandingNormalizer::new();
        let mut forward = |text: String| {
            let normalized = normalizer.push(&text);
            if normalized.is_empty() {
                true
            } else {
                on_text(normalized.into_owned())
            }
        };
        let outcome = match model {
            LoadedModel::Remote {
                model, endpoint, ..
            } => {
                let turn = ChatTurn {
                    prefix: None,
                    stop: Vec::new(),
                    ..Self::turn(request)
                };
                remote::stream(&self.client, &endpoint, &model, &turn, &mut forward)
                    .await
                    .map_err(|detail| RuntimeError::new(500, detail))
            }
            LoadedModel::Mlx { model_id, .. } => {
                let image = if request.document {
                    None
                } else {
                    self.image(request)
                };
                let mut prompt = self.mlx_prompt(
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
        };
        drop(forward);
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
        payload["capabilities"] = json!({
            "llm_extraction_ready": lattice_extraction_enabled(self.env()) && self.llm_ready(),
        });
        payload
    }

    pub async fn shutdown(&self) {
        self.unload_all().await;
        self.servers.stop_all().await;
    }
}

pub fn lattice_extraction_enabled(env: &(dyn Fn(&str) -> Option<String> + Send + Sync)) -> bool {
    lattice_core::extract::llm::enabled(env("LATTICEAI_LLM_EXTRACTION").as_deref())
}

#[cfg(test)]
mod tests;
