use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::watch;

use super::discovery::{
    self, effective_roots_summary, env_model_dirs, mark_loaded_models, scan_local_models,
    validate_allowed_model_path, DiscoveryOptions, DiscoverySettings, DiscoverySettingsPatch,
    DiscoverySnapshot,
};
use super::fit_launch::{constrain_to_ram, fit_request, plan_on_device};
use super::fit_planner::FitEngine;
use super::progress::{cancel_key, DownloadBoard};
use super::registry::LoadedModel;
use super::{ModelRuntime, RuntimeError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResidentModelMemory {
    pub model_id: String,
    pub display_name: String,
    pub engine: String,
    pub memory_bytes: u64,
    pub last_used_at: u64,
}

#[derive(Debug, Clone)]
struct ResidentFootprint {
    display_name: String,
    engine: String,
    memory_bytes: u64,
    last_used_at: u64,
}

pub(super) struct ResidencyTracker {
    footprints: Mutex<BTreeMap<String, ResidentFootprint>>,
    explicit_max_local: Option<usize>,
}

impl ResidencyTracker {
    pub(super) fn new(explicit_max_local: Option<usize>) -> Self {
        Self {
            footprints: Mutex::new(BTreeMap::new()),
            explicit_max_local: explicit_max_local.map(|n| n.max(1)),
        }
    }

    pub(super) fn record(&self, key: &str, engine: &str, display_name: &str, memory_bytes: u64) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut map = self
            .footprints
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.insert(
            key.to_string(),
            ResidentFootprint {
                display_name: display_name.to_string(),
                engine: engine.to_string(),
                memory_bytes,
                last_used_at: now,
            },
        );
    }

    pub(super) fn forget(&self, key: &str) {
        let mut map = self
            .footprints
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.remove(key);
        let global = format!("{key}::global");
        map.remove(&global);
        if let Some((plain, _)) = key.split_once("::") {
            map.remove(plain);
        }
    }

    pub(super) fn clear(&self) {
        self.footprints
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    fn get(&self, key: &str) -> Option<ResidentFootprint> {
        let map = self
            .footprints
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.get(key).cloned().or_else(|| {
            key.split_once("::")
                .and_then(|(plain, _)| map.get(plain).cloned())
        })
    }

    pub(super) fn memory_for(&self, key: &str) -> u64 {
        self.get(key).map_or(0, |f| f.memory_bytes)
    }
}

fn friendly_display_name(model_id: &str) -> String {
    let plain = model_id.split_once("::").map_or(model_id, |(left, _)| left);
    let body = plain
        .strip_prefix("local_mlx:")
        .or_else(|| plain.strip_prefix("mlx:"))
        .or_else(|| plain.strip_prefix("llamacpp:"))
        .or_else(|| plain.strip_prefix("ollama:"))
        .or_else(|| plain.strip_prefix("vllm:"))
        .or_else(|| plain.strip_prefix("lmstudio:"))
        .or_else(|| plain.strip_prefix("omlx:"))
        .unwrap_or(plain);
    let path = Path::new(body);
    if path.is_absolute() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or(body);
        return name
            .strip_suffix(".gguf")
            .or_else(|| name.strip_suffix(".GGUF"))
            .unwrap_or(name)
            .to_string();
    }
    body.to_string()
}

fn engine_of_loaded(key: &str, model: &LoadedModel) -> String {
    match model {
        LoadedModel::Mlx { .. } => "local_mlx".into(),
        #[cfg(unix)]
        LoadedModel::Native(_) => "llamacpp".into(),
        LoadedModel::Remote { provider, .. } => provider.clone(),
    }
    .if_empty_then(|| {
        key.split_once(':')
            .map_or_else(|| "local_mlx".into(), |(p, _)| p.to_string())
    })
}

trait EmptyFallback {
    fn if_empty_then(self, fallback: impl FnOnce() -> String) -> String;
}

impl EmptyFallback for String {
    fn if_empty_then(self, fallback: impl FnOnce() -> String) -> String {
        if self.is_empty() {
            fallback()
        } else {
            self
        }
    }
}

fn path_weight_bytes(path: &Path) -> u64 {
    if path.is_file() {
        return std::fs::metadata(path).map_or(0, |m| m.len());
    }
    if path.is_dir() {
        let Ok(entries) = std::fs::read_dir(path) else {
            return 0;
        };
        return entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let ext = p.extension().and_then(|x| x.to_str())?;
                if ext.eq_ignore_ascii_case("safetensors") || ext.eq_ignore_ascii_case("gguf") {
                    std::fs::metadata(&p).ok().map(|m| m.len())
                } else {
                    None
                }
            })
            .fold(0u64, u64::saturating_add);
    }
    0
}

struct ActiveLoad {
    generation: u64,
    key: String,
    model_id: String,
    cancel: watch::Sender<bool>,
}

pub(super) struct TransitionGate {
    lock: tokio::sync::Mutex<()>,
    in_flight: Mutex<Option<ActiveLoad>>,
    next_gen: AtomicU64,
}

impl Default for TransitionGate {
    fn default() -> Self {
        Self {
            lock: tokio::sync::Mutex::new(()),
            in_flight: Mutex::new(None),
            next_gen: AtomicU64::new(1),
        }
    }
}

pub(super) struct ActiveLoadGuard<'a> {
    gate: &'a TransitionGate,
    generation: u64,
}

impl Drop for ActiveLoadGuard<'_> {
    fn drop(&mut self) {
        let mut slot = self
            .gate
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot
            .as_ref()
            .is_some_and(|a| a.generation == self.generation)
        {
            *slot = None;
        }
    }
}

impl TransitionGate {
    pub(super) fn preempt_other(&self, incoming_model_id: &str, board: &DownloadBoard) {
        let incoming = cancel_key(incoming_model_id);
        let guard = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(active) = guard.as_ref() {
            if active.key != incoming {
                board.request_cancel(&active.model_id);
                let _ = active.cancel.send(true);
            }
        }
    }

    pub(super) fn cancel_matching(&self, model_id: &str) {
        let target = cancel_key(model_id);
        let guard = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(active) = guard.as_ref() {
            if target.is_empty() || target == "*" || active.key == target {
                let _ = active.cancel.send(true);
            }
        }
    }

    pub(super) async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.lock.lock().await
    }

    pub(super) fn register_active(
        &self,
        model_id: &str,
    ) -> (ActiveLoadGuard<'_>, watch::Receiver<bool>) {
        let generation = self.next_gen.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = watch::channel(false);
        let mut slot = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(ActiveLoad {
            generation,
            key: cancel_key(model_id),
            model_id: model_id.to_string(),
            cancel: tx,
        });
        (
            ActiveLoadGuard {
                gate: self,
                generation,
            },
            rx,
        )
    }
}

pub(super) fn canonical_engine(engine: &str) -> String {
    let lowered = engine.trim().to_ascii_lowercase();
    match lowered.as_str() {
        "mlx" | "local-mlx" => "local_mlx".into(),
        "openmlx" => "omlx".into(),
        "llama.cpp" | "llama-cpp" => "llamacpp".into(),
        "lm-studio" => "lmstudio".into(),
        _ => lowered,
    }
}

pub(super) fn download_block(provider: &str, model: &str) -> RuntimeError {
    RuntimeError::structured(
        409,
        json!({
            "status": "unavailable",
            "capability": "model_download",
            "provider": provider,
            "model": model,
            "reason": "Model files are not present locally. Lattice AI does not start outbound model downloads by default, and token/model presence alone never authorizes network activity.",
            "action": "Use the explicit pull/prepare flow with download consent, or set LATTICEAI_ALLOW_MODEL_DOWNLOADS=true.",
        }),
    )
}

pub(super) fn engine_install_block(engine: &str) -> RuntimeError {
    RuntimeError::structured(
        409,
        json!({
            "status": "unavailable",
            "capability": "engine_install",
            "engine": engine,
            "reason": "The requested local runtime is not installed. Lattice AI does not run package-manager or installer commands from Model Load.",
            "action": "Install the runtime explicitly (see Library → Engines), then load the model again.",
        }),
    )
}

pub(super) fn inspect_loaded_metadata(
    path: &std::path::Path,
) -> Option<super::LoadedModelMetadata> {
    let manifest = if path.is_file() {
        lattice_model_manifest::inspect_artifact(path, String::new()).ok()?
    } else if path.is_dir() {
        if let Ok(m) = lattice_model_manifest::safetensors::inspect_directory(path, String::new()) {
            m
        } else {
            let gguf = std::fs::read_dir(path)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .find(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
                })?;
            lattice_model_manifest::inspect_artifact(&gguf, String::new()).ok()?
        }
    } else {
        return None;
    };
    Some(super::LoadedModelMetadata {
        model_digest: manifest.digest,
        trained_context: manifest.arch.trained_context,
        recommended_sampling: manifest.recommended_sampling,
        chat_template: manifest.template.map(|t| t.raw),
    })
}

pub(super) async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

fn canonical_resident_id(key: &str, engine: &str) -> String {
    let plain = key.split_once("::").map_or(key, |(left, _)| left);
    if engine == "local_mlx" && !plain.starts_with("local_mlx:") && !plain.starts_with("mlx:") {
        return format!("local_mlx:{plain}");
    }
    if engine == "llamacpp" && !plain.starts_with("llamacpp:") {
        return format!("llamacpp:{plain}");
    }
    plain.to_string()
}

impl ModelRuntime {
    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    pub fn discovery_settings(&self) -> DiscoverySettings {
        DiscoverySettings::load(&self.data_dir, &self.config.home)
    }

    pub fn discovery_settings_json(&self) -> Value {
        let settings = self.discovery_settings();
        let env_dirs = env_model_dirs(&self.config.home, self.env());
        let include_downloads =
            settings.include_downloads || discovery::downloads_env_enabled(self.env());
        let effective_roots =
            effective_roots_summary(&self.config.home, &settings, self.env(), include_downloads);
        json!({
            "custom_dirs": settings.custom_dirs,
            "include_downloads": settings.include_downloads,
            "env_dirs": env_dirs,
            "effective_roots": effective_roots,
        })
    }

    pub async fn update_discovery_settings(
        &self,
        patch: DiscoverySettingsPatch,
    ) -> Result<Value, RuntimeError> {
        let mut settings = self.discovery_settings();
        settings
            .apply_patch(patch, &self.config.home)
            .map_err(|detail| RuntimeError::new(400, detail))?;
        settings
            .save(&self.data_dir)
            .map_err(|detail| RuntimeError::new(500, detail))?;
        let snapshot = self.discover_local_models(true, None).await;
        let env_dirs = env_model_dirs(&self.config.home, self.env());
        let include_downloads =
            settings.include_downloads || discovery::downloads_env_enabled(self.env());
        let effective_roots =
            effective_roots_summary(&self.config.home, &settings, self.env(), include_downloads);
        Ok(json!({
            "status": "ok",
            "custom_dirs": settings.custom_dirs,
            "include_downloads": settings.include_downloads,
            "env_dirs": env_dirs,
            "effective_roots": effective_roots,
            "local_models": snapshot.local_models,
            "local_discovery": {
                "custom_dirs": snapshot.custom_dirs,
                "include_downloads": snapshot.include_downloads,
                "scanned_roots": snapshot.scanned_roots,
                "last_scanned_at": snapshot.last_scanned_at,
            },
        }))
    }

    pub async fn discover_local_models(
        &self,
        rescan: bool,
        include_downloads_override: Option<bool>,
    ) -> DiscoverySnapshot {
        let use_cache = !rescan && include_downloads_override.is_none();
        if use_cache {
            let cached = self
                .discovery_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if let Some(mut snapshot) = cached {
                let (loaded, _, current) = self.registry.model_snapshot();
                mark_loaded_models(&mut snapshot.local_models, &loaded, current.as_deref());
                return snapshot;
            }
        }
        let ollama_tags = if self.binaries().installed("ollama", false) {
            self.servers.ollama_tags(self.env()).await
        } else {
            None
        };
        let hw = self.servers.hardware_profile(&self.config.home).await;
        let home = self.config.home.clone();
        let data_dir = self.data_dir.clone();
        let env = std::sync::Arc::clone(&self.config.env);
        let ram_gb = self.host().ram_gb;
        let options = DiscoveryOptions {
            include_downloads_override,
        };
        let mut snapshot = match lattice_base::resource::tasks::spawn_cpu(
            "runtime.discover_local_models",
            lattice_base::resource::WorkClass::Interactive,
            move || {
                scan_local_models(
                    &home,
                    &data_dir,
                    env.as_ref(),
                    &hw,
                    ram_gb,
                    ollama_tags.as_ref(),
                    options,
                )
            },
        )
        .await
        {
            Ok(snapshot) => snapshot,
            Err(_) => scan_local_models(
                &self.config.home,
                &self.data_dir,
                self.env(),
                &self.servers.hardware_profile(&self.config.home).await,
                self.host().ram_gb,
                None,
                options,
            ),
        };
        let (loaded, _, current) = self.registry.model_snapshot();
        mark_loaded_models(&mut snapshot.local_models, &loaded, current.as_deref());
        if include_downloads_override.is_none() {
            *self
                .discovery_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(snapshot.clone());
        }
        snapshot
    }

    pub async fn rescan_local_models(&self, include_downloads_override: Option<bool>) -> Value {
        let snapshot = self
            .discover_local_models(true, include_downloads_override)
            .await;
        let memory = self.runtime_memory_state().await;
        json!({
            "status": "ok",
            "local_models": snapshot.local_models,
            "local_discovery": {
                "custom_dirs": snapshot.custom_dirs,
                "include_downloads": snapshot.include_downloads,
                "scanned_roots": snapshot.scanned_roots,
                "last_scanned_at": snapshot.last_scanned_at,
            },
            "memory": memory,
        })
    }

    pub async fn local_memory_budget_bytes(&self) -> u64 {
        let hw = self.servers.hardware_profile(&self.config.home).await;
        constrain_to_ram(hw, self.host().ram_gb).1
    }

    pub fn set_resident_memory_bytes(&self, key: &str, engine: &str, memory_bytes: u64) {
        self.residency
            .record(key, engine, &friendly_display_name(key), memory_bytes);
    }

    pub(super) async fn estimate_model_memory_bytes(
        &self,
        provider: &str,
        local_path: Option<&Path>,
        download: &Value,
    ) -> u64 {
        if let Some(planned) = download
            .pointer("/fit_plan/estimated_memory_bytes")
            .or_else(|| download.pointer("/launch/fit_plan/estimated_memory_bytes"))
            .and_then(Value::as_u64)
            .filter(|&bytes| bytes > 0)
        {
            return planned;
        }
        if let Some(path) = local_path {
            let probe = if path.is_file() {
                path.parent().unwrap_or(path)
            } else {
                path
            };
            let hw = self.servers.hardware_profile(probe).await;
            let (constrained_hw, budget) = constrain_to_ram(hw, self.host().ram_gb);
            let fit_engine = if provider == "local_mlx" {
                FitEngine::Mlx
            } else {
                FitEngine::LlamaCpp
            };
            if let Ok(manifest) = lattice_model_manifest::inspect_artifact(path, String::new()) {
                let req = fit_request(fit_engine, budget, Vec::new());
                if let Ok(plan) = plan_on_device(&constrained_hw, &manifest, &req) {
                    if plan.estimated_memory_bytes > 0 {
                        return plan.estimated_memory_bytes;
                    }
                }
                if manifest.bytes.total_weight_bytes > 0 {
                    return manifest.bytes.total_weight_bytes.saturating_mul(12) / 10;
                }
            }
            let raw_bytes = path_weight_bytes(path);
            if raw_bytes > 0 {
                return raw_bytes.saturating_mul(12) / 10;
            }
        }
        0
    }

    pub(super) fn resident_models_snapshot(&self) -> Vec<ResidentModelMemory> {
        self.registry
            .local_entries()
            .into_iter()
            .map(|(key, model, last_used)| {
                let plain = key
                    .split_once("::")
                    .map_or_else(|| key.clone(), |(left, _)| left.to_string());
                let tracked = self.residency.get(&key);
                let engine = tracked
                    .as_ref()
                    .map(|f| f.engine.clone())
                    .unwrap_or_else(|| engine_of_loaded(&key, &model));
                let display_name = tracked
                    .as_ref()
                    .map(|f| f.display_name.clone())
                    .unwrap_or_else(|| friendly_display_name(&plain));
                let memory_bytes = tracked.as_ref().map_or(0, |f| f.memory_bytes);
                let last_used_at = if last_used > 0 {
                    last_used
                } else {
                    tracked.as_ref().map_or(0, |f| f.last_used_at)
                };
                let model_id = canonical_resident_id(&key, &engine);
                ResidentModelMemory {
                    model_id,
                    display_name,
                    engine,
                    memory_bytes,
                    last_used_at,
                }
            })
            .collect()
    }

    pub async fn runtime_memory_state(&self) -> Value {
        let sys = lattice_sys::memory();
        let total_bytes = if sys.total > 0 {
            sys.total
        } else {
            (self.host().ram_gb * 1024f64.powi(3)) as u64
        };
        let available_ram_gb = sys
            .available
            .map(|bytes| (bytes as f64 / 1024f64.powi(3) * 10.0).round() / 10.0)
            .or(self.host().available_ram_gb);
        let budget_bytes = self.local_memory_budget_bytes().await;
        let resident_models = self.resident_models_snapshot();
        let used_bytes = resident_models
            .iter()
            .fold(0u64, |acc, item| acc.saturating_add(item.memory_bytes));
        let mlx_info = self.mlx.sysinfo().await;
        let mlx_active = mlx_info
            .as_ref()
            .and_then(|v| v.get("active_bytes").and_then(Value::as_u64))
            .unwrap_or(0);
        let active_bytes = if mlx_active > 0 {
            mlx_active
        } else {
            used_bytes
        };
        let gpu_mem_gb = mlx_info
            .as_ref()
            .and_then(|v| v.get("gpu_mem_gb").and_then(Value::as_f64))
            .unwrap_or_else(|| (used_bytes as f64 / 1024f64.powi(3) * 100.0).round() / 100.0);
        let gpu_mem_pct = mlx_info
            .as_ref()
            .and_then(|v| v.get("gpu_mem_pct").and_then(Value::as_f64))
            .unwrap_or_else(|| {
                if total_bytes > 0 {
                    (used_bytes as f64 / total_bytes as f64 * 1000.0).round() / 10.0
                } else {
                    0.0
                }
            });
        let loaded_model = self.current_model().map(|id| {
            id.split_once("::")
                .map_or_else(|| id.clone(), |(plain, _)| plain.to_string())
        });
        json!({
            "active_bytes": active_bytes,
            "total_bytes": total_bytes,
            "budget_bytes": budget_bytes,
            "used_bytes": used_bytes,
            "resident_models": resident_models,
            "gpu_mem_gb": gpu_mem_gb,
            "gpu_mem_pct": gpu_mem_pct,
            "ram_gb": (self.host().ram_gb * 10.0).round() / 10.0,
            "available_ram_gb": available_ram_gb,
            "loaded_model": loaded_model,
        })
    }

    pub(super) fn validate_external_path(&self, raw: &str) -> Result<PathBuf, RuntimeError> {
        let settings = self.discovery_settings();
        validate_allowed_model_path(
            raw,
            &self.config.home,
            &self.data_dir,
            &settings,
            self.env(),
            None,
        )
        .map_err(|detail| RuntimeError::new(403, detail))
    }

    pub(super) async fn unload_ollama_remote(&self, base_url: &str, model: &str) -> bool {
        let root = base_url.trim_end_matches('/').trim_end_matches("/v1");
        let url = format!("{root}/api/generate");
        let body = json!({"model": model, "keep_alive": 0});
        self.client
            .post(&url)
            .json(&body)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }

    fn evicted_id_for(&self, key: &str) -> String {
        let engine = self
            .residency
            .get(key)
            .map(|f| f.engine)
            .or_else(|| {
                self.registry
                    .resolve(Some(key))
                    .ok()
                    .flatten()
                    .map(|(_, model)| engine_of_loaded(key, &model))
            })
            .unwrap_or_default();
        canonical_resident_id(key, &engine)
    }

    pub(super) async fn evict_for_budget(
        &self,
        incoming_key: &str,
        incoming_bytes: u64,
        single_server_provider: Option<&str>,
    ) -> Vec<String> {
        let budget_bytes = self.local_memory_budget_bytes().await;
        let mut evicted = Vec::new();
        let lru = self.registry.local_lru_order(incoming_key);
        let mut remaining: Vec<(String, u64)> = lru
            .into_iter()
            .map(|key| {
                let bytes = self.residency.memory_for(&key);
                (key, bytes)
            })
            .collect();

        if let Some(provider) = single_server_provider {
            let prefix = format!("{provider}:");
            let mut next_remaining = Vec::with_capacity(remaining.len());
            for (key, bytes) in remaining {
                if key.starts_with(&prefix) {
                    let reported = self.evicted_id_for(&key);
                    self.release_model(&key).await;
                    evicted.push(reported);
                } else {
                    next_remaining.push((key, bytes));
                }
            }
            remaining = next_remaining;
        }

        let explicit_cap = self.residency.explicit_max_local;
        let mut idx = 0usize;
        while idx < remaining.len() {
            let remaining_count = remaining.len() - idx;
            let current_used: u64 = remaining[idx..]
                .iter()
                .fold(0u64, |acc, (_, b)| acc.saturating_add(*b));
            let over_budget =
                budget_bytes > 0 && current_used.saturating_add(incoming_bytes) > budget_bytes;
            let over_cap = explicit_cap.is_some_and(|cap| remaining_count >= cap);
            if !over_budget && !over_cap {
                break;
            }
            let (victim, _) = &remaining[idx];
            let reported = self.evicted_id_for(victim);
            self.release_model(victim).await;
            evicted.push(reported);
            idx += 1;
        }
        evicted
    }

    pub(super) fn record_loaded_footprint(&self, key: &str, provider: &str, memory_bytes: u64) {
        self.residency
            .record(key, provider, &friendly_display_name(key), memory_bytes);
    }

    pub(super) async fn unload_serialized(&self, model_id: &str, owner: Option<&str>) -> Value {
        let plain = model_id
            .split_once("::")
            .map_or(model_id, |(plain, _)| plain);
        self.board.request_cancel(plain);
        self.transition.cancel_matching(plain);
        let _lifecycle = self.transition.lock().await;
        let _turn = self
            .replacement(plain.split(':').next().unwrap_or_default())
            .await;
        let Some(id) = self.resolve_unload_key(model_id, owner) else {
            let (loaded, _, current) = self.registry.model_snapshot();
            let memory = self.runtime_memory_state().await;
            return json!({
                "status": "ok",
                "unloaded": plain,
                "process_released": false,
                "is_loaded": false,
                "loaded": loaded,
                "current": current,
                "memory": memory,
            });
        };
        let mut result = self.release_model(&id).await;
        if owner.is_some() {
            result["unloaded"] = json!(plain);
        }
        let (loaded, _, current) = self.registry.model_snapshot();
        result["is_loaded"] = json!(false);
        result["loaded"] = json!(loaded);
        result["current"] = json!(current);
        result["memory"] = self.runtime_memory_state().await;
        result
    }

    pub(super) fn resolve_explicit_local_path(
        &self,
        explicit_path: Option<&PathBuf>,
        model: &str,
    ) -> Result<Option<PathBuf>, RuntimeError> {
        let candidate = explicit_path.cloned().or_else(|| {
            PathBuf::from(model)
                .is_absolute()
                .then(|| PathBuf::from(model))
        });
        match candidate {
            Some(raw) => self
                .validate_external_path(&raw.to_string_lossy())
                .map(Some),
            None => Ok(None),
        }
    }

    pub(super) fn resolve_unload_key(&self, model_id: &str, owner: Option<&str>) -> Option<String> {
        let plain = model_id
            .split_once("::")
            .map_or(model_id, |(plain, _)| plain);
        let mut candidates = vec![plain.to_string()];
        if let Some(rest) = plain
            .strip_prefix("local_mlx:")
            .or_else(|| plain.strip_prefix("mlx:"))
        {
            candidates.push(rest.to_string());
        }
        if !plain.starts_with('/') && !plain.contains(':') {
            candidates.push(format!("/{plain}"));
        }
        if let Some(owner) = owner {
            for candidate in &candidates {
                let scoped = format!("{candidate}::{owner}");
                if self.registry.contains(&scoped) {
                    return Some(scoped);
                }
            }
            for candidate in &candidates {
                if self.registry.contains(candidate) {
                    return Some(candidate.clone());
                }
            }
            return None;
        }
        if self.registry.contains(model_id) {
            return Some(model_id.to_string());
        }
        for candidate in &candidates {
            if self.registry.contains(candidate) {
                return Some(candidate.clone());
            }
            let global = format!("{candidate}::global");
            if self.registry.contains(&global) {
                return Some(global);
            }
        }
        let loaded = self.registry.loaded_ids();
        for candidate in &candidates {
            let scoped_prefix = format!("{candidate}::");
            if let Some(found) = loaded.iter().find(|k| k.starts_with(&scoped_prefix)) {
                return Some(found.clone());
            }
        }
        None
    }
}

#[cfg(test)]
#[path = "local_hub_tests.rs"]
mod tests;
