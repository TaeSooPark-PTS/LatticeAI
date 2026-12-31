use std::path::PathBuf;

use lattice_egress::llm_http::ollama;
use serde_json::{json, Value};

use super::catalog;
use super::context_plan::planned_context;
use super::fit_launch;
use super::heal::Recipe;
use super::hf::{self, normalize_omlx_repo};
use super::hf_fetch::{download_snapshot, SnapshotRequest};
use super::local_hub::{canonical_engine, download_block, engine_install_block};
use super::progress::{payload, ProgressSink, ProgressUpdate};
use super::providers::{endpoint, parse_model_ref};
use super::registry::LoadedModel;
use super::servers::{engine_support, Binaries};
use super::{Generation, ModelRuntime, RuntimeError};

pub const LOCAL_ENGINES: [&str; 6] = [
    "local_mlx",
    "omlx",
    "ollama",
    "vllm",
    "lmstudio",
    "llamacpp",
];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LoadRequest {
    pub model_id: String,
    pub engine: Option<String>,
    pub owner: Option<String>,
    pub allow_download: bool,
    pub draft_model_id: Option<String>,
    pub local_path: Option<String>,
}

fn emit(progress: &Option<ProgressSink>, stage: &str, message: &str, update: ProgressUpdate) {
    if let Some(sink) = progress {
        sink(payload(stage, message, &update));
    }
}

fn at(percent: f64, indeterminate: bool) -> ProgressUpdate {
    ProgressUpdate {
        percent: Some(percent),
        indeterminate,
        ..ProgressUpdate::default()
    }
}

fn cached(detail: &str) -> ProgressUpdate {
    ProgressUpdate {
        percent: Some(100.0),
        detail: Some(detail.to_string()),
        eta_seconds: Some(0.0),
        ..ProgressUpdate::default()
    }
}

struct Prepared {
    provider: String,
    model: String,
    model_id: String,
    download: Value,
    ollama_local: bool,
    local_path: Option<PathBuf>,
    /// Where a model server started by this host reads the model from.
    served_from: Option<PathBuf>,
    evicted: Vec<String>,
}

impl ModelRuntime {
    fn downloads_allowed(&self, consent: bool) -> bool {
        let flag = |key: &str| {
            self.env()(key).is_some_and(|value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
        };
        consent || flag("LATTICEAI_ALLOW_MODEL_DOWNLOADS") || flag("LATTICEAI_AUTOLOAD_MODELS")
    }

    fn default_local_engine(&self) -> String {
        let binaries = self.binaries();
        if self.host().apple_silicon() {
            let omlx_only = binaries.installed("omlx", false) && !self.mlx_ready();
            return if omlx_only { "omlx" } else { "local_mlx" }.into();
        }
        ["ollama", "llamacpp", "vllm", "lmstudio"]
            .iter()
            .find(|candidate| binaries.installed(candidate, false))
            .unwrap_or(&"ollama")
            .to_string()
    }

    pub fn binaries(&self) -> Binaries<'_> {
        Binaries {
            home: &self.config.home,
            env: self.env(),
        }
    }

    pub fn normalize_request(&self, model_id: &str, engine: Option<&str>) -> String {
        let raw = model_id.trim().to_string();
        let mut hint = engine.map(canonical_engine).unwrap_or_default();
        if hint == "auto" {
            hint = self.default_local_engine();
        }
        let (prefixed, model_name) = match raw.split_once(':') {
            Some((prefix, rest)) if LOCAL_ENGINES.contains(&canonical_engine(prefix).as_str()) => {
                (Some(canonical_engine(prefix)), rest.trim().to_string())
            }
            _ => (None, raw.clone()),
        };
        let provider = prefixed.unwrap_or_else(|| {
            if hint.is_empty() {
                "local_mlx".into()
            } else {
                hint.clone()
            }
        });
        let lookup = normalize_omlx_repo(&model_name);
        let aliases = {
            let direct = catalog::engine_aliases(&model_name);
            if direct.is_empty() {
                catalog::engine_aliases(&lookup)
            } else {
                direct
            }
        };
        let resolved = match aliases.get(&provider) {
            Some(mapped) if provider == "local_mlx" => mapped.clone(),
            Some(mapped) => format!("{provider}:{mapped}"),
            None => raw,
        };
        if matches!(hint.as_str(), "local_mlx") {
            if let Some(rest) = resolved
                .strip_prefix("local_mlx:")
                .or_else(|| resolved.strip_prefix("mlx:"))
            {
                return rest.trim().to_string();
            }
        }
        if !hint.is_empty() && hint != "local_mlx" && !resolved.contains(':') {
            return format!("{hint}:{resolved}");
        }
        resolved
    }

    pub fn provider_for(&self, model_id: &str, engine: Option<&str>) -> String {
        let normalized = self.normalize_request(model_id, engine);
        let parsed = parse_model_ref(&normalized);
        if parsed.is_mlx() {
            "local_mlx".into()
        } else {
            parsed.provider
        }
    }

    fn compatibility(&self, model: &str, provider: &str) -> Value {
        catalog::runtime_compatibility(model, provider, self.mlx_ready())
    }

    async fn plan_mlx_fit(&self, prepared: &mut Prepared) -> Result<(), RuntimeError> {
        let Some(dir) = prepared.local_path.clone().filter(|path| path.is_dir()) else {
            return Ok(());
        };
        let hardware = self.servers.hardware_profile(&dir).await;
        let model = prepared.model.clone();
        let ram_gb = self.host().ram_gb;
        let outcome = lattice_base::resource::tasks::spawn_cpu(
            "runtime.mlx_fit",
            lattice_base::resource::WorkClass::Interactive,
            move || fit_launch::plan_mlx(hardware, &dir, &model, ram_gb),
        )
        .await
        .map_err(|error| RuntimeError::new(500, error.to_string()))?;
        match outcome {
            Ok(Some(plan)) => {
                prepared.download["fit_plan"] = json!(plan);
                prepared.download["explanation"] = json!(plan.explanation);
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(refusal) => Err(RuntimeError::structured(refusal.status(), refusal.detail())),
        }
    }

    async fn ensure_engine(&self, provider: &str) -> Result<(), RuntimeError> {
        let (supported, reason) = engine_support(provider, self.host());
        if !supported {
            return Err(RuntimeError::new(
                400,
                reason.unwrap_or("unsupported engine"),
            ));
        }
        if !self.binaries().installed(provider, self.mlx_ready()) {
            return Err(engine_install_block(provider));
        }
        Ok(())
    }

    async fn hf_source(
        &self,
        provider: &str,
        download_provider: &str,
        model: &str,
        consent: bool,
        progress: &Option<ProgressSink>,
        cached_message: &str,
    ) -> Result<(String, Value, Option<PathBuf>), RuntimeError> {
        let env = self.env();
        if let Some(path) = hf::resolve_local_model(&self.config.home, model, provider, env) {
            emit(progress, "download", cached_message, cached(model));
            return Ok((
                model.to_string(),
                json!({"provider": provider, "model": model, "path": path.to_string_lossy(), "cached": true}),
                Some(path),
            ));
        }
        if !self.downloads_allowed(consent) {
            return Err(download_block(provider, model));
        }
        let repo = if provider == "omlx" {
            normalize_omlx_repo(model)
        } else {
            model.to_string()
        };
        let sink = self.board.sink(repo.clone(), progress.clone());
        let result = download_snapshot(SnapshotRequest {
            home: &self.config.home,
            repo_id: &repo,
            provider: download_provider,
            env,
            board: &self.board,
            progress: Some(sink),
        })
        .await
        .map_err(|error| RuntimeError::new(error.status, error.detail))?;
        let active = result
            .get("gated_fallback")
            .and_then(Value::as_bool)
            .filter(|fallback| *fallback)
            .and_then(|_| result.get("fallback_repo").and_then(Value::as_str))
            .unwrap_or(model)
            .to_string();
        let path = result
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        Ok((active, result, path))
    }

    async fn prepare(
        &self,
        provider: &str,
        model: &str,
        model_id: &str,
        consent: bool,
        explicit_path: Option<&PathBuf>,
        progress: &Option<ProgressSink>,
    ) -> Result<Prepared, RuntimeError> {
        let mut prepared = Prepared {
            provider: provider.to_string(),
            model: model.to_string(),
            model_id: model_id.to_string(),
            download: Value::Null,
            ollama_local: false,
            local_path: None,
            served_from: None,
            evicted: Vec::new(),
        };
        if LOCAL_ENGINES.contains(&provider) {
            emit(
                progress,
                "engine",
                "실행 엔진을 확인하는 중입니다.",
                at(2.0, true),
            );
            self.ensure_engine(provider).await?;
            emit(
                progress,
                "engine",
                "실행 엔진 준비가 완료되었습니다.",
                at(10.0, false),
            );
        }
        let binaries = self.binaries();
        match provider {
            "local_mlx" | "huggingface" => {
                if let Some(canonical) = self.resolve_explicit_local_path(explicit_path, model)? {
                    emit(
                        progress,
                        "download",
                        "로컬 모델 경로를 확인했습니다.",
                        cached(model),
                    );
                    prepared.download = json!({"model": model, "path": canonical.to_string_lossy(), "cached": true});
                    prepared.local_path = Some(canonical);
                    return Ok(prepared);
                }
                let (active, download, path) = self
                    .hf_source(
                        "local_mlx",
                        "local_mlx",
                        model,
                        consent,
                        progress,
                        "이미 다운로드된 모델을 확인했습니다.",
                    )
                    .await?;
                prepared.model_id = active.clone();
                prepared.model = active;
                prepared.download = download;
                prepared.local_path = path;
            }
            "ollama" => {
                emit(
                    progress,
                    "engine",
                    "Ollama 서버를 확인하는 중입니다.",
                    at(12.0, true),
                );
                let tags = self
                    .servers
                    .ensure_ollama(
                        &binaries,
                        planned_context("ollama", self.host().ram_gb, self.env()),
                    )
                    .await
                    .map_err(|error| RuntimeError::new(error.status, error.detail))?;
                if let Some(local) = ollama::locality(&tags, model) {
                    prepared.ollama_local = local;
                    emit(
                        progress,
                        "download",
                        "이미 다운로드된 Ollama 모델을 확인했습니다.",
                        cached(model),
                    );
                    prepared.download =
                        json!({"provider": "ollama", "model": model, "cached": true});
                } else {
                    if !self.downloads_allowed(consent) {
                        return Err(download_block("ollama", model));
                    }
                    if ollama::cloud_name(model) {
                        super::cloud_allowed_by_organization(model)?;
                    }
                    prepared.download = self.pull_ollama(model, progress).await?;
                    prepared.ollama_local = self
                        .servers
                        .ollama_tags(self.env())
                        .await
                        .and_then(|tags| ollama::locality(&tags, model))
                        == Some(true);
                }
            }
            "omlx" => {
                let (_, download, _) = self
                    .hf_source(
                        "omlx",
                        "local_mlx",
                        model,
                        consent,
                        progress,
                        "이미 다운로드된 모델을 확인했습니다.",
                    )
                    .await?;
                emit(
                    progress,
                    "server",
                    "oMLX 서버를 시작하는 중입니다.",
                    at(92.0, true),
                );
                let served = self
                    .servers
                    .ensure_omlx(&binaries, model, self.host())
                    .await
                    .map_err(|error| RuntimeError::new(error.status, error.detail))?;
                let mut download = download;
                download["provider"] = json!("omlx");
                download["model"] = json!(served);
                download["server_ready"] = json!(true);
                prepared.model_id = format!("omlx:{served}");
                prepared.model = served;
                prepared.download = download;
            }
            "vllm" | "llamacpp" => {
                let cached_message = if provider == "llamacpp" {
                    "이미 다운로드된 GGUF 모델을 확인했습니다."
                } else {
                    "이미 다운로드된 모델을 확인했습니다."
                };
                let direct_local = if provider == "llamacpp" {
                    self.resolve_explicit_local_path(explicit_path, model)?
                } else {
                    None
                };
                let (active, mut download, path) = if let Some(canonical) = direct_local {
                    emit(progress, "download", cached_message, cached(model));
                    (
                        model.to_string(),
                        json!({"provider": provider, "model": model, "path": canonical.to_string_lossy(), "cached": true}),
                        Some(canonical),
                    )
                } else if provider == "vllm" && binaries.vllm_metal_python().is_some() {
                    (
                        model.to_string(),
                        json!({"provider": "vllm", "model": model, "cached": true}),
                        None,
                    )
                } else {
                    self.hf_source(provider, provider, model, consent, progress, cached_message)
                        .await?
                };
                let incoming_bytes = self
                    .estimate_model_memory_bytes(provider, path.as_deref(), &download)
                    .await;
                let single_srv =
                    (provider != "llamacpp" || !binaries.native_enabled()).then_some(provider);
                prepared.evicted = self
                    .evict_for_budget(&format!("{provider}:{active}"), incoming_bytes, single_srv)
                    .await;
                let message = if provider == "llamacpp" {
                    "llama.cpp 서버를 시작하는 중입니다."
                } else {
                    "vLLM 서버를 시작하는 중입니다."
                };
                emit(progress, "server", message, at(92.0, true));
                #[cfg(unix)]
                if provider == "llamacpp" && binaries.native_enabled() {
                    let dir =
                        path.ok_or_else(|| RuntimeError::new(400, "missing GGUF directory"))?;
                    let file = self
                        .servers
                        .native_model(&dir, &active, self.host().ram_gb, self.env())
                        .await
                        .map_err(|e| RuntimeError::new(e.status, e.detail))?;
                    prepared.local_path = Some(file);
                    prepared.model_id = format!("llamacpp:{active}");
                    prepared.model = active;
                    download["launch"] = json!({"engine":"lattice-engine"});
                    prepared.download = download;
                    return Ok(prepared);
                }
                let outcome = if provider == "llamacpp" {
                    let dir = path.clone().ok_or_else(|| {
                        RuntimeError::new(500, "다운로드된 GGUF 파일을 찾지 못했습니다.")
                    })?;
                    self.servers
                        .replace_llamacpp(&binaries, &active, &dir, self.host().ram_gb, || {
                            self.retire_server(provider, None)
                        })
                        .await
                } else {
                    self.servers
                        .replace_vllm(&binaries, &active, path.as_deref(), || {
                            self.retire_server(provider, None)
                        })
                        .await
                        .map(|()| Value::Null)
                };
                let launch = outcome.map_err(|error| match error.structured {
                    Some(payload) => RuntimeError::structured(error.status, payload),
                    None => RuntimeError::new(error.status, error.detail),
                })?;
                self.retire_server(provider, Some(&active));
                if !launch.is_null() {
                    download["launch"] = launch;
                }
                download["provider"] = json!(provider);
                download["model"] = json!(active);
                download["server_ready"] = json!(true);
                prepared.served_from = path;
                prepared.model_id = format!("{provider}:{active}");
                prepared.model = active;
                prepared.download = download;
            }
            "lmstudio" => {
                let downloaded = self.servers.lmstudio_models(self.env(), false).await;
                let known = downloaded.iter().any(|item| {
                    item.get("key").and_then(Value::as_str).map(str::trim) == Some(model)
                });
                if !known && !self.downloads_allowed(consent) {
                    return Err(download_block("lmstudio", model));
                }
                emit(
                    progress,
                    "download",
                    "LM Studio 모델을 확인하는 중입니다.",
                    at(35.0, true),
                );
                let ensured = self
                    .servers
                    .ensure_lmstudio_model(
                        &binaries,
                        model,
                        planned_context("lmstudio", self.host().ram_gb, self.env()),
                    )
                    .await
                    .map_err(|error| RuntimeError::new(error.status, error.detail))?;
                let resolved = ensured
                    .get("instance_id")
                    .and_then(Value::as_str)
                    .or_else(|| ensured.get("resolved_model").and_then(Value::as_str))
                    .unwrap_or(model)
                    .trim()
                    .to_string();
                prepared.model_id = format!("lmstudio:{resolved}");
                prepared.model = resolved;
                prepared.download = ensured;
            }
            _ => emit(
                progress,
                "engine",
                "모델 연결을 준비하는 중입니다.",
                at(30.0, true),
            ),
        }
        Ok(prepared)
    }

    async fn pull_ollama(
        &self,
        model: &str,
        progress: &Option<ProgressSink>,
    ) -> Result<Value, RuntimeError> {
        emit(
            progress,
            "download",
            "Ollama 모델 다운로드를 시작합니다.",
            ProgressUpdate {
                percent: Some(0.0),
                detail: Some(model.into()),
                indeterminate: true,
                ..ProgressUpdate::default()
            },
        );
        let base = endpoint("ollama", self.env(), None)
            .map(|endpoint| endpoint.base_url)
            .unwrap_or_else(|| "http://localhost:11434/v1".into());
        let root = base
            .trim_end_matches('/')
            .trim_end_matches("/v1")
            .to_string();
        let sink = progress.clone();
        let detail = model.to_string();
        let report = move |completed: u64, total: Option<u64>| {
            if let Some(sink) = &sink {
                let percent = total
                    .filter(|total| *total > 0)
                    .map(|total| completed as f64 * 100.0 / total as f64);
                sink(payload(
                    "download",
                    "Ollama 모델 다운로드 중입니다.",
                    &ProgressUpdate {
                        percent,
                        detail: Some(detail.clone()),
                        downloaded_bytes: Some(completed),
                        total_bytes: total,
                        indeterminate: percent.is_none(),
                        ..ProgressUpdate::default()
                    },
                ));
            }
        };
        crate::download::ollama_pull(&root, model, Some(&report))
            .await
            .map_err(|error| RuntimeError::new(500, error.to_string()))?;
        emit(
            progress,
            "download",
            "Ollama 모델 다운로드가 완료되었습니다.",
            cached(model),
        );
        Ok(json!({"provider": "ollama", "model": model, "returncode": 0}))
    }

    async fn register(
        &self,
        prepared: &mut Prepared,
        owner: Option<&str>,
        draft: Option<&str>,
        requested: &str,
        cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<String, RuntimeError> {
        let parsed = parse_model_ref(&prepared.model_id);
        #[cfg(unix)]
        if parsed.provider == "llamacpp" && self.binaries().native_enabled() {
            let key = &prepared.model_id;
            if matches!(self.loaded(Some(key)),Some((_,LoadedModel::Native(engine))) if engine.active())
                && self.registry.touch_current(key)
            {
                return Ok(format!("Cached: {key}"));
            }
            let binary = self
                .binaries()
                .native_engine()
                .ok_or_else(|| RuntimeError::new(400, "missing lattice-engine"))?;
            let file = prepared
                .local_path
                .as_ref()
                .ok_or_else(|| RuntimeError::new(400, "missing GGUF"))?;
            let bytes = self
                .estimate_model_memory_bytes("llamacpp", Some(file), &prepared.download)
                .await;
            prepared
                .evicted
                .extend(self.evict_for_budget(key, bytes, None).await);
            let engine = self
                .servers
                .start_native(
                    &binary,
                    file,
                    self.engine_ledger.get().map(AsRef::as_ref),
                    self.host().ram_gb,
                    self.env(),
                )
                .await
                .map_err(super::delegate::decode_error)?;
            self.registry
                .insert(key, LoadedModel::Native(std::sync::Arc::new(engine)));
            self.record_loaded_footprint(key, "llamacpp", bytes);
            self.healer.remember(
                key,
                Recipe {
                    provider: "lattice-engine".into(),
                    model: prepared.model.clone(),
                    path: Some(file.clone()),
                },
            );
            return Ok(format!("Native engine ready: {key}"));
        }
        if !parsed.is_mlx() {
            let user_key = owner.and_then(|owner| {
                self.config
                    .user_keys
                    .as_ref()
                    .and_then(|keys| keys(owner, &parsed.provider))
            });
            let mut target = endpoint(&parsed.provider, self.env(), user_key.as_deref())
                .ok_or_else(|| {
                    RuntimeError::new(
                        400,
                        format!("Unsupported cloud provider: {}", parsed.provider),
                    )
                })?;
            if parsed.provider == "ollama" {
                target.local_server = prepared.ollama_local;
            }
            if !target.is_on_this_machine() {
                super::cloud_allowed_by_organization(&parsed.model)?;
            }
            if target.api_key.is_none() {
                let env_key = catalog::providers()
                    .get(&parsed.provider)
                    .and_then(|config| config.get("env_key"))
                    .and_then(Value::as_str)
                    .unwrap_or("API key");
                return Err(RuntimeError::new(
                    400,
                    format!("Missing API key env var: {env_key}"),
                ));
            }
            let key = format!(
                "{}:{}::{}",
                parsed.provider,
                parsed.model,
                owner.filter(|owner| !owner.is_empty()).unwrap_or("global")
            );
            let local_remote = target.is_on_this_machine();
            let bytes = if local_remote {
                self.estimate_model_memory_bytes(
                    &parsed.provider,
                    prepared.served_from.as_deref(),
                    &prepared.download,
                )
                .await
            } else {
                0
            };
            if parsed.provider == "ollama" && prepared.ollama_local {
                prepared
                    .evicted
                    .extend(self.evict_for_budget(&key, bytes, None).await);
            }
            self.registry.insert(
                &key,
                LoadedModel::Remote {
                    provider: parsed.provider.clone(),
                    model: parsed.model.clone(),
                    endpoint: target,
                },
            );
            if local_remote {
                self.record_loaded_footprint(&key, &parsed.provider, bytes);
            }
            if super::SINGLE_MODEL_SERVERS.contains(&parsed.provider.as_str())
                && self.servers.running(&parsed.provider).await.is_some()
            {
                self.healer.remember(
                    &key,
                    Recipe {
                        provider: parsed.provider.clone(),
                        model: parsed.model.clone(),
                        path: prepared.served_from.clone(),
                    },
                );
            }
            return Ok(format!("Cloud provider ready: {key}"));
        }
        let key = match draft {
            Some(draft) => format!("{}_{draft}", prepared.model_id),
            None => prepared.model_id.clone(),
        };
        let ids = [requested, &prepared.model, &prepared.model_id, &key];
        let cancelled = || RuntimeError::new(499, "모델 로드가 취소되었습니다.");
        if self.board.is_cancelled(&ids) {
            return Err(cancelled());
        }
        if self.registry.touch_current(&key) {
            return Ok(format!("Cached: {key}"));
        }
        let path = prepared
            .local_path
            .clone()
            .or_else(|| {
                hf::resolve_local_model(&self.config.home, &prepared.model, "local_mlx", self.env())
            })
            .ok_or_else(|| {
                RuntimeError::new(
                    500,
                    format!("{} 모델 파일을 찾지 못했습니다.", prepared.model),
                )
            })?;
        let draft_path = draft.and_then(|draft| {
            hf::resolve_local_model(&self.config.home, draft, "local_mlx", self.env())
        });
        if self.board.is_cancelled(&ids) || *cancel_rx.borrow() {
            return Err(cancelled());
        }
        let bytes = self
            .estimate_model_memory_bytes("local_mlx", Some(&path), &prepared.download)
            .await;
        prepared
            .evicted
            .extend(self.evict_for_budget(&key, bytes, None).await);
        if self.board.is_cancelled(&ids) || *cancel_rx.borrow() {
            return Err(cancelled());
        }
        let path_str = path.to_string_lossy();
        let load_future = self.mlx.load(
            &key,
            &path_str,
            draft_path.as_deref().and_then(|path| path.to_str()),
        );
        let loader = tokio::select! {
            res = load_future => res.map_err(|detail| RuntimeError::new(503, detail))?,
            () = super::local_hub::wait_cancel(cancel_rx) => {
                let _ = self.mlx.unload(&key).await;
                return Err(cancelled());
            }
        };
        if !self.board.unless_cancelled(&ids, || {
            self.registry.insert(
                &key,
                LoadedModel::Mlx {
                    model_id: key.clone(),
                    loader_kind: loader.clone(),
                },
            );
            self.record_loaded_footprint(&key, "local_mlx", bytes);
        }) {
            self.mlx.unload(&key).await.map_err(|error| {
                RuntimeError::new(
                    503,
                    format!("취소한 모델을 메모리에서 내리지 못했습니다. {error}"),
                )
            })?;
            return Err(cancelled());
        }
        Ok(format!("Success: {key} ({loader})"))
    }

    async fn smoke(&self, key: &str) -> Value {
        let mut probe = Generation::chat("Reply with the single word OK.");
        probe.model_id = Some(key.to_string());
        probe.max_tokens = 16;
        probe.temperature = 0.0;
        probe.cite_sources = false;
        probe.context = Some("You are a health check. Answer briefly.".into());
        match self.generate(&probe).await {
            Ok(text) if !text.trim().is_empty() => {
                json!({"ok": true, "status": "ok", "sample": text.chars().take(80).collect::<String>()})
            }
            Ok(_) => json!({"ok": false, "status": "degraded", "reason": "empty reply"}),
            Err(error) => json!({"ok": false, "status": "degraded", "reason": error.message()}),
        }
    }

    pub async fn prepare_and_load(
        &self,
        request: &LoadRequest,
        progress: Option<ProgressSink>,
    ) -> Result<Value, RuntimeError> {
        let model_id = self.normalize_request(&request.model_id, request.engine.as_deref());
        if model_id.is_empty() {
            return Err(RuntimeError::new(400, "모델 식별자가 비어 있습니다."));
        }
        super::allowed_by_organization(&model_id)?;
        if let Some(draft) = &request.draft_model_id {
            super::allowed_by_organization(draft)?;
        }
        let parsed = parse_model_ref(&model_id);
        let provider = if parsed.is_mlx() {
            "local_mlx".to_string()
        } else {
            parsed.provider.clone()
        };
        let compatibility = self.compatibility(&parsed.model, &provider);
        if compatibility.get("supported") == Some(&Value::Bool(false)) {
            return Err(RuntimeError::structured(400, compatibility));
        }
        let mirrors = hf::public_mirrors(&parsed.model);
        self.transition.preempt_other(&model_id, &self.board);
        let _loading = if parsed.is_mlx() || !mirrors.is_empty() {
            Some(
                self.board
                    .begin_model_load(
                        &[&request.model_id, &model_id, &parsed.model],
                        &mirrors,
                        request.draft_model_id.as_deref(),
                    )
                    .ok_or_else(|| RuntimeError::new(409, "같은 모델을 이미 준비하고 있습니다."))?,
            )
        } else {
            self.board.clear_cancel(&model_id);
            self.board.clear_cancel(&parsed.model);
            None
        };
        let _lifecycle = self.transition.lock().await;
        let (_active_load, mut cancel_rx) = self.transition.register_active(&model_id);
        let explicit_path = request
            .local_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        let replacement = self.replacement(&provider).await;
        let ids = [&request.model_id[..], &model_id[..], &parsed.model[..]];
        if self.board.is_cancelled(&ids) || *cancel_rx.borrow() {
            return Err(RuntimeError::new(499, "모델 로드가 취소되었습니다."));
        }
        let mut prepared = tokio::select! {
            res = self.prepare(&provider, &parsed.model, &model_id, request.allow_download, explicit_path.as_ref(), &progress) => res?,
            () = super::local_hub::wait_cancel(&mut cancel_rx) => {
                self.release_single_model_server(&provider).await;
                return Err(RuntimeError::new(499, "모델 로드가 취소되었습니다."));
            }
        };
        let cancel_ids = [
            &request.model_id[..],
            &model_id[..],
            &parsed.model[..],
            &prepared.model_id[..],
        ];
        if (replacement.is_some() || *cancel_rx.borrow())
            && (self.board.is_cancelled(&cancel_ids) || *cancel_rx.borrow())
        {
            self.release_single_model_server(&provider).await;
            return Err(RuntimeError::new(499, "모델 로드가 취소되었습니다."));
        }
        if prepared.provider == "local_mlx" {
            if self.board.is_cancelled(&cancel_ids) || *cancel_rx.borrow() {
                return Err(RuntimeError::new(499, "모델 로드가 취소되었습니다."));
            }
            self.plan_mlx_fit(&mut prepared).await?;
        }
        emit(
            &progress,
            "load",
            "모델을 메모리에 로드하는 중입니다.",
            at(96.0, true),
        );
        let owner = request
            .owner
            .as_deref()
            .map(str::trim)
            .filter(|owner| !owner.is_empty());
        let message = self
            .register(
                &mut prepared,
                owner,
                request.draft_model_id.as_deref(),
                &request.model_id,
                &mut cancel_rx,
            )
            .await?;
        let current = self.registry.current();
        if let (Some(key), Some(path)) = (&current, &prepared.local_path) {
            if let Some(meta) = super::local_hub::inspect_loaded_metadata(path) {
                self.set_model_metadata(key, meta);
            }
        }
        drop(replacement);
        drop(_active_load);
        drop(_lifecycle);
        emit(
            &progress,
            "smoke_test",
            "채팅 호환성 테스트 중입니다.",
            at(98.0, true),
        );
        let smoke = match &current {
            Some(key) => self.smoke(key).await,
            None => json!({"ok": false, "status": "unknown"}),
        };
        let ready = smoke.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let load_id = if prepared.provider == "local_mlx" {
            prepared.model.clone()
        } else {
            format!("{}:{}", prepared.provider, prepared.model)
        };
        emit(
            &progress,
            "done",
            "모델 준비가 완료되었습니다.",
            ProgressUpdate {
                percent: Some(100.0),
                eta_seconds: Some(0.0),
                ..ProgressUpdate::default()
            },
        );
        let downloaded = prepared.download.is_object()
            && prepared.download.get("cached") != Some(&Value::Bool(true));
        let (loaded_ids, _, _) = self.registry.model_snapshot();
        Ok(json!({
            "status": "ok",
            "message": message,
            "model": prepared.model_id,
            "current": current,
            "loaded": loaded_ids,
            "evicted": prepared.evicted,
            "engine": prepared.provider,
            "installed_now": false,
            "download": prepared.download,
            "resolution": {
                "input_id": request.model_id.trim(),
                "engine": prepared.provider,
                "provider": prepared.provider,
                "resolved_model": prepared.model,
                "download_id": prepared.model,
                "load_id": load_id,
                "expected_current": current,
                "display_name": request.model_id.trim(),
                "metadata": {"engine_hint": request.engine.as_deref().map(canonical_engine).unwrap_or_default()},
            },
            "downloaded": downloaded,
            "is_loaded": true,
            "memory": self.runtime_memory_state().await,
            "ready_to_chat": ready,
            "compatibility_status": smoke.get("status").cloned().unwrap_or(json!("unknown")),
            "smoke_test": smoke,
        }))
    }
}
