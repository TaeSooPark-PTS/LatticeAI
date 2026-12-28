use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_base::resource::kv::SlotKeeper;
use lattice_egress::child::{confine, ChildGateway, ChildReach};
use lattice_egress::llm_http::ollama;
use serde_json::{json, Value};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::providers::{endpoint, EnvLookup};

mod arguments;
mod binaries;
pub(crate) mod eye;
mod llama;
pub mod llama_mmproj;
mod lmstudio;
#[cfg(unix)]
pub mod native;
mod slot_files;
pub use arguments::omlx_args;
pub use binaries::{find_on_path, Binaries};
pub use lmstudio::{find_lmstudio_key, lmstudio_native_base};
use lmstudio::{lmstudio_auth, LmStudioCache};

pub(crate) use llama::drafting_pays;
pub(crate) use llama::llama_bundle;
pub use llama::{
    free_loopback_port, parse_version, random_key, ready_timeout, EngineFacts, LaunchEngine,
    LlamaBinary, PublishedEndpoints, API_KEY_ENV as LLAMACPP_API_KEY_ENV,
    BASE_URL_ENV as LLAMACPP_BASE_URL_ENV,
};

#[derive(Debug, Clone, PartialEq)]
pub struct HostFacts {
    pub os: &'static str,
    pub arch: &'static str,
    pub ram_gb: f64,
    pub available_ram_gb: Option<f64>,
}

impl HostFacts {
    pub fn current(ram_bytes: Option<u64>) -> Self {
        let memory = lattice_sys::memory();
        let total = ram_bytes.or((memory.total > 0).then_some(memory.total));
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            ram_gb: total.map_or(16.0, |bytes| bytes as f64 / 1024f64.powi(3)),
            available_ram_gb: memory.available.map(|bytes| bytes as f64 / 1024f64.powi(3)),
        }
    }

    pub fn apple_silicon(&self) -> bool {
        self.os == "macos" && self.arch == "aarch64"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerError {
    pub status: u16,
    pub detail: String,
    pub structured: Option<Value>,
}

impl ServerError {
    pub fn new(status: u16, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
            structured: None,
        }
    }

    pub fn structured(status: u16, detail: impl Into<String>, payload: Value) -> Self {
        Self {
            status,
            detail: detail.into(),
            structured: Some(payload),
        }
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}

pub fn engine_support(engine: &str, host: &HostFacts) -> (bool, Option<&'static str>) {
    match engine {
        "local_mlx" if !host.apple_silicon() => {
            (false, Some("MLX는 Apple Silicon macOS에서만 지원됩니다."))
        }
        "omlx" if !host.apple_silicon() => {
            (false, Some("oMLX는 Apple Silicon macOS에서만 지원됩니다."))
        }
        "vllm" if host.os == "windows" => (
            false,
            Some("vLLM은 Windows native 자동 설치보다 WSL2/Linux 환경을 권장합니다."),
        ),
        "vllm" if host.os == "macos" && !host.apple_silicon() => (
            false,
            Some("vLLM Metal 자동 설치는 Apple Silicon macOS에서만 지원됩니다."),
        ),
        _ => (true, None),
    }
}

pub type HardwareProbe = Arc<dyn Fn(&Path) -> lattice_sys::HardwareProfile + Send + Sync>;

pub fn measured_hardware_probe() -> HardwareProbe {
    let measured = Arc::new(crate::runtime::hw_measure::MeasuredHardware::default());
    Arc::new(move |model_dir| measured.profile(model_dir))
}

/// Where an Ollama that this program started loads models from.
const OLLAMA_HOSTS: [&str; 3] = [
    "registry.ollama.ai",
    "ollama.com",
    ".r2.cloudflarestorage.com",
];

#[derive(Clone)]
pub struct ServerManager {
    client: lattice_egress::Client,
    processes: Arc<Mutex<BTreeMap<String, Child>>>,
    turns: Arc<[Mutex<()>; 2]>,
    ollama_gateway: Arc<Mutex<Option<ChildGateway>>>,
    lmstudio_cache: LmStudioCache,
    published: PublishedEndpoints,
    log_dir: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
    slot_keeper: Arc<std::sync::OnceLock<Arc<dyn SlotKeeper>>>,
    engine_facts: Arc<std::sync::RwLock<Option<EngineFacts>>>,
    hardware: HardwareProbe,
}

impl ServerManager {
    pub fn new(client: lattice_egress::Client) -> Self {
        Self {
            client,
            turns: Arc::default(),
            processes: Arc::new(Mutex::new(BTreeMap::new())),
            ollama_gateway: Arc::new(Mutex::new(None)),
            lmstudio_cache: Arc::new(Mutex::new(None)),
            published: PublishedEndpoints::default(),
            log_dir: None,
            runtime_dir: None,
            slot_keeper: Arc::default(),
            engine_facts: Arc::default(),
            hardware: measured_hardware_probe(),
        }
    }

    async fn server_turn(&self, provider: &str) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        let i = super::SINGLE_MODEL_SERVERS
            .iter()
            .position(|p| *p == provider)?;
        Some(self.turns[i].lock().await)
    }

    pub async fn hardware_profile(&self, model_dir: &Path) -> lattice_sys::HardwareProfile {
        let probe = Arc::clone(&self.hardware);
        let dir = model_dir.to_path_buf();
        match lattice_base::resource::tasks::spawn_cpu(
            "runtime.hardware_probe",
            lattice_base::resource::WorkClass::Interactive,
            move || probe(&dir),
        )
        .await
        {
            Ok(profile) => profile,
            Err(_) => lattice_sys::detect_for(Some(model_dir)),
        }
    }

    pub fn with_hardware(mut self, probe: HardwareProbe) -> Self {
        self.hardware = probe;
        self
    }

    pub fn with_log_dir(mut self, log_dir: Option<PathBuf>) -> Self {
        self.log_dir = log_dir;
        self
    }

    pub fn with_runtime_dir(mut self, runtime_dir: Option<PathBuf>) -> Self {
        self.runtime_dir = runtime_dir;
        self
    }

    /// Lets the servers started from now on continue prompts of an earlier run.
    pub fn install_slot_keeper(&self, keeper: Arc<dyn SlotKeeper>) -> bool {
        self.slot_keeper.set(keeper).is_ok()
    }

    pub fn mmproj_cache(&self) -> Option<llama_mmproj::MmprojCompatCache> {
        self.runtime_dir
            .as_deref()
            .map(llama_mmproj::MmprojCompatCache::in_runtime_dir)
    }

    async fn get_json(&self, url: &str, auth: Option<&str>, timeout: Duration) -> Option<Value> {
        let mut request = self.client.get(url).timeout(timeout);
        if let Some(auth) = auth {
            request = request.header(lattice_egress::header::AUTHORIZATION, auth);
        }
        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json().await.ok()
    }

    pub async fn lmstudio_models(&self, env: EnvLookup<'_>, force: bool) -> Vec<Value> {
        let mut cache = self.lmstudio_cache.lock().await;
        if let Some((at, models)) = cache.as_ref() {
            if !force && at.elapsed() < Duration::from_secs(10) {
                return models.clone();
            }
        }
        let url = format!("{}/api/v1/models", lmstudio_native_base(env));
        let Some(payload) = self
            .get_json(&url, Some(&lmstudio_auth(env)), Duration::from_millis(2500))
            .await
        else {
            return cache
                .as_ref()
                .map(|(_, models)| models.clone())
                .unwrap_or_default();
        };
        let models = payload
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        *cache = Some((Instant::now(), models.clone()));
        models
    }

    pub async fn served_models(&self, provider: &str, env: EnvLookup<'_>) -> Vec<String> {
        if provider == "lmstudio" {
            let mut out: Vec<String> = Vec::new();
            for item in self.lmstudio_models(env, false).await {
                let instances = item
                    .get("loaded_instances")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if instances.is_empty() {
                    continue;
                }
                let ids: Vec<String> = instances
                    .iter()
                    .filter_map(|instance| instance.get("id").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect();
                let key = item
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                for id in if ids.is_empty() { vec![key] } else { ids } {
                    if !id.is_empty() && !out.contains(&id) {
                        out.push(id);
                    }
                }
            }
            return out;
        }
        let Some(target) = endpoint(provider, env, None) else {
            return Vec::new();
        };
        let auth = format!(
            "Bearer {}",
            target
                .api_key
                .clone()
                .unwrap_or_else(|| provider.to_string())
        );
        let url = format!("{}/models", target.base_url.trim_end_matches('/'));
        self.get_json(&url, Some(&auth), Duration::from_millis(2500))
            .await
            .and_then(|payload| payload.get("data").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
            .collect()
    }

    pub async fn wait_for_model(
        &self,
        provider: &str,
        model: Option<&str>,
        timeout: Duration,
        env: EnvLookup<'_>,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let served = self.served_models(provider, env).await;
            if !served.is_empty()
                && model.is_none_or(|model| served.iter().any(|item| item == model))
            {
                return true;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        false
    }

    pub async fn ollama_pulled(&self, env: EnvLookup<'_>) -> Vec<String> {
        let tags = self.ollama_tags(env).await.unwrap_or_default();
        ollama::names(&tags).map(str::to_owned).collect()
    }

    pub(super) async fn ollama_tags(&self, env: EnvLookup<'_>) -> Option<Value> {
        let base = endpoint("ollama", env, None)?.base_url;
        ollama::tags(&self.client, &base).await
    }

    pub(crate) async fn spawn(
        &self,
        label: &str,
        program: &Path,
        args: &[String],
        envs: &[(&str, String)],
    ) -> Result<(), ServerError> {
        let command = confine(program, args, ChildReach::ThisMachine);
        self.spawn_as(label, command, envs).await
    }

    async fn spawn_as(
        &self,
        label: &str,
        command: std::process::Command,
        envs: &[(&str, String)],
    ) -> Result<(), ServerError> {
        let child = Command::from(command)
            .envs(envs.iter().map(|(key, value)| (*key, value.as_str())))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| ServerError::new(500, format!("{label} 서버 시작 실패: {error}")))?;
        let mut processes = self.processes.lock().await;
        if processes.contains_key(label) {
            return Err(ServerError::new(409, "Server already owned"));
        }
        processes.insert(label.to_owned(), child);
        Ok(())
    }

    async fn reap(&self, label: &str) -> Result<bool, ServerError> {
        let mut processes = self.processes.lock().await;
        let slots = self.published.withdraw(label);
        let Some(child) = processes.remove(label) else {
            return Ok(false);
        };
        drop(processes);
        Self::terminate(label, child, async move {
            if let Some(slots) = slots {
                slots.keep_all().await;
            }
        })
        .await
    }

    async fn terminate(
        label: &str,
        mut child: Child,
        keep: impl std::future::Future<Output = ()>,
    ) -> Result<bool, ServerError> {
        if child.try_wait().ok().flatten().is_some() {
            return Ok(false);
        }
        {
            let kept = tokio::time::timeout(slot_files::FAREWELL, keep).await;
            if kept.is_err() {
                tracing::warn!("{label} stopped before every prompt was kept");
            }
        }
        let _ = child.start_kill();
        match tokio::time::timeout(Duration::from_secs(15), child.wait()).await {
            Ok(_) => Ok(true),
            Err(_) => Err(ServerError::new(
                409,
                format!("이전 {label} 프로세스가 종료되지 않아 새 서버를 시작할 수 없습니다."),
            )),
        }
    }

    pub async fn running(&self, label: &str) -> Option<u32> {
        let mut processes = self.processes.lock().await;
        let child = processes.get_mut(label)?;
        match child.try_wait() {
            Ok(None) => child.id(),
            _ => {
                processes.remove(label);
                None
            }
        }
    }

    pub async fn release(&self, label: &str) -> Result<bool, ServerError> {
        let _turn = self.server_turn(label).await;
        self.reap(label).await
    }

    pub async fn stop(&self, label: &str) {
        let _ = self.release(label).await;
    }

    pub async fn stop_all(&self) {
        let mut labels: Vec<String> = self.processes.lock().await.keys().cloned().collect();
        for label in super::SINGLE_MODEL_SERVERS {
            if !labels.iter().any(|name| name == label) {
                labels.push(label.to_string());
            }
        }
        for label in labels {
            let _ = self.release(&label).await;
        }
    }

    pub async fn ensure_ollama(
        &self,
        binaries: &Binaries<'_>,
        context_tokens: u32,
    ) -> Result<Value, ServerError> {
        let binary = binaries
            .ollama()
            .ok_or_else(|| ServerError::new(400, "Ollama가 설치되지 않았습니다."))?;
        if let Some(tags) = self.ollama_tags(binaries.env).await {
            return Ok(tags);
        }
        let mut envs = vec![("OLLAMA_NO_CLOUD", "1".to_owned())];
        if (binaries.env)("OLLAMA_CONTEXT_LENGTH").is_none() {
            envs.push(("OLLAMA_CONTEXT_LENGTH", context_tokens.to_string()));
        }
        let gateway = ChildGateway::open(OLLAMA_HOSTS)
            .await
            .map_err(|error| ServerError::new(500, format!("ollama 서버 시작 실패: {error}")))?;
        let command = confine(&binary, ["serve"], ChildReach::Serving(&gateway));
        self.spawn_as("ollama", command, &envs).await?;
        *self.ollama_gateway.lock().await = Some(gateway);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Some(tags) = self.ollama_tags(binaries.env).await {
                return Ok(tags);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(ServerError::new(
            500,
            "Ollama 서버를 자동으로 시작하지 못했습니다.",
        ))
    }

    pub async fn ensure_lmstudio(&self, binaries: &Binaries<'_>) -> Result<(), ServerError> {
        let url = format!("{}/api/v1/models", lmstudio_native_base(binaries.env));
        let auth = "Bearer lmstudio";
        if self
            .get_json(&url, Some(auth), Duration::from_millis(2500))
            .await
            .is_some()
        {
            return Ok(());
        }
        let cli = binaries.lms().ok_or_else(|| {
            ServerError::new(
                400,
                "LM Studio CLI를 찾지 못했습니다. LM Studio를 설치한 뒤 다시 시도하세요.",
            )
        })?;
        // WHY: this only wakes the LM Studio app of the user, which keeps its own connections.
        let mut command = std::process::Command::new(&cli);
        command.args(["server", "start"]);
        self.spawn_as("lmstudio", command, &[]).await?;
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            if self
                .get_json(&url, Some(auth), Duration::from_millis(2500))
                .await
                .is_some()
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Err(ServerError::new(
            500,
            "LM Studio Local Server를 자동으로 시작하지 못했습니다.",
        ))
    }

    async fn post_json(
        &self,
        url: &str,
        body: &Value,
        auth: &str,
        timeout: Duration,
    ) -> Result<Value, ServerError> {
        let response = self
            .client
            .post(url)
            .header(lattice_egress::header::AUTHORIZATION, auth)
            .json(body)
            .timeout(timeout)
            .send()
            .await
            .map_err(|error| ServerError::new(500, error.to_string()))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            let tail: String = text
                .chars()
                .rev()
                .take(2000)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Err(ServerError::new(
                500,
                if tail.is_empty() {
                    status.to_string()
                } else {
                    tail
                },
            ));
        }
        serde_json::from_str(&text).map_err(|error| ServerError::new(500, error.to_string()))
    }

    pub async fn ensure_lmstudio_model(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        context_tokens: u32,
    ) -> Result<Value, ServerError> {
        self.ensure_lmstudio(binaries).await?;
        let env = binaries.env;
        let base = lmstudio_native_base(env);
        let auth = lmstudio_auth(env);
        let mut models = self.lmstudio_models(env, false).await;
        let mut key = find_lmstudio_key(model, &models);
        if key.is_none() {
            let job = self
                .post_json(
                    &format!("{base}/api/v1/models/download"),
                    &json!({"model": model}),
                    &auth,
                    Duration::from_secs(30),
                )
                .await
                .map_err(|error| {
                    ServerError::new(
                        500,
                        format!("LM Studio 모델 다운로드 실패: {}", error.detail),
                    )
                })?;
            let status = job
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let job_id = job
                .get("job_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if !matches!(status, "completed" | "already_downloaded") && !job_id.is_empty() {
                self.poll_lmstudio_download(&base, &auth, &job_id).await?;
            }
            models = self.lmstudio_models(env, true).await;
            key = find_lmstudio_key(model, &models);
        }
        let key = key.unwrap_or_else(|| model.to_string());
        let loaded = models
            .iter()
            .find(|item| item.get("key").and_then(Value::as_str) == Some(key.as_str()))
            .and_then(|item| item.get("loaded_instances"))
            .and_then(Value::as_array)
            .is_some_and(|instances| !instances.is_empty());
        if loaded {
            return Ok(
                json!({"provider": "lmstudio", "model": model, "resolved_model": key, "server_ready": true, "cached": true}),
            );
        }
        let outcome = self
            .post_json(
                &format!("{base}/api/v1/models/load"),
                &json!({"model": key, "context_length": context_tokens}),
                &auth,
                Duration::from_secs(120),
            )
            .await
            .map_err(|error| {
                ServerError::new(500, format!("LM Studio 모델 로드 실패: {}", error.detail))
            })?;
        if outcome.get("status").and_then(Value::as_str) != Some("loaded") {
            return Err(ServerError::new(
                500,
                format!("LM Studio 모델 로드 실패: {outcome}"),
            ));
        }
        Ok(json!({
            "provider": "lmstudio",
            "model": model,
            "resolved_model": key,
            "instance_id": outcome.get("instance_id"),
            "server_ready": true,
            "cached": false,
        }))
    }

    async fn poll_lmstudio_download(
        &self,
        base: &str,
        auth: &str,
        job_id: &str,
    ) -> Result<(), ServerError> {
        let deadline = Instant::now() + Duration::from_secs(3600);
        while Instant::now() < deadline {
            let polled = self
                .get_json(
                    &format!("{base}/api/v1/models/download/status/{job_id}"),
                    Some(auth),
                    Duration::from_secs(30),
                )
                .await
                .unwrap_or_default();
            match polled.get("status").and_then(Value::as_str) {
                Some("completed") => return Ok(()),
                Some("failed") => {
                    return Err(ServerError::new(
                        500,
                        format!("LM Studio 모델 다운로드 실패: {polled}"),
                    ))
                }
                _ => tokio::time::sleep(Duration::from_secs(2)).await,
            }
        }
        Err(ServerError::new(
            408,
            "LM Studio 모델 다운로드 시간이 초과되었습니다.",
        ))
    }

    pub async fn ensure_vllm(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        model_dir: Option<&Path>,
    ) -> Result<(), ServerError> {
        self.replace_vllm(binaries, model, model_dir, || {}).await
    }

    pub(crate) async fn replace_vllm(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        model_dir: Option<&Path>,
        retire: impl FnOnce(),
    ) -> Result<(), ServerError> {
        let env = binaries.env;
        let _turn = self.server_turn("vllm").await;
        let served = self.served_models("vllm", env).await;
        if served.iter().any(|item| item == model) {
            return Ok(());
        }
        let metal = binaries.vllm_metal_python();
        let binary = binaries.vllm();
        if metal.is_none() && binary.is_none() {
            return Err(ServerError::new(400, "vLLM runtime이 설치되지 않았습니다."));
        }
        if served.is_empty() || self.running("vllm").await.is_some() {
            retire();
        }
        if !self.reap("vllm").await? && !served.is_empty() {
            return Err(ServerError::new(
                409,
                "다른 vLLM 서버가 이미 실행 중입니다. 현재 서버를 종료한 뒤 다시 시도하세요.",
            ));
        }
        let (program, args) = arguments::vllm_command(metal, binary, model_dir, model)?;
        let command = confine(&program, &args, ChildReach::ThisMachine);
        let child = Command::from(command)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| ServerError::new(500, e.to_string()))?;
        if !self
            .wait_for_model("vllm", Some(model), Duration::from_secs(90), env)
            .await
        {
            return Err(ServerError::new(
                500,
                "vLLM 서버가 모델을 자동 로드하지 못했습니다.",
            ));
        }
        self.processes.lock().await.insert("vllm".into(), child);
        Ok(())
    }

    pub async fn ensure_omlx(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        host: &HostFacts,
    ) -> Result<String, ServerError> {
        let env = binaries.env;
        let repo = super::hf::normalize_omlx_repo(model.trim());
        let served_name = if repo.contains('/') {
            repo.replace('/', "--")
        } else {
            model.trim().to_string()
        };
        let served = self.served_models("omlx", env).await;
        if served.contains(&served_name) {
            return Ok(served_name);
        }
        if served.contains(&repo) {
            return Ok(repo);
        }
        let binary = binaries.omlx().ok_or_else(|| {
            ServerError::new(
                400,
                "oMLX가 설치되지 않았습니다. `brew tap jundot/omlx https://github.com/jundot/omlx && brew install jundot/omlx/omlx`로 설치하세요.",
            )
        })?;
        let base = endpoint("omlx", env, None)
            .map(|endpoint| endpoint.base_url)
            .unwrap_or_else(|| "http://127.0.0.1:8000/v1".into());
        let port = lattice_egress::Url::parse(&base)
            .ok()
            .and_then(|url| url.port())
            .unwrap_or(8000);
        if self.running("omlx").await.is_none() && served.is_empty() {
            self.spawn(
                "omlx",
                &binary,
                &omlx_args(port, host, binaries.home, env),
                &[],
            )
            .await?;
        }
        if !self
            .wait_for_model("omlx", Some(&served_name), Duration::from_secs(90), env)
            .await
        {
            if self.served_models("omlx", env).await.contains(&repo) {
                return Ok(repo);
            }
            return Err(ServerError::new(
                500,
                format!("oMLX 서버가 모델({served_name})을 로드하지 못했습니다."),
            ));
        }
        Ok(served_name)
    }
}

#[cfg(test)]
#[path = "servers_tests.rs"]
pub(super) mod tests;
