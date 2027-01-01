use serde_json::{json, Value};

use super::catalog;
use super::heal::Recipe;
use super::hf;
use super::load::{cached, emit, Prepared};
use super::progress::{payload, ProgressSink, ProgressUpdate};
use super::providers::{endpoint, parse_model_ref};
use super::registry::LoadedModel;
use super::{Generation, ModelRuntime, RuntimeError};

impl ModelRuntime {
    pub(super) async fn pull_ollama(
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

    pub(super) async fn register(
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

    pub(super) async fn smoke(&self, key: &str) -> Value {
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
}
