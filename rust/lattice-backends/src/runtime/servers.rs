use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::providers::{endpoint, EnvLookup};

#[derive(Debug, Clone, PartialEq)]
pub struct HostFacts {
    pub os: &'static str,
    pub arch: &'static str,
    pub ram_gb: f64,
    pub available_ram_gb: Option<f64>,
}

impl HostFacts {
    pub fn current(ram_bytes: Option<u64>) -> Self {
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            ram_gb: ram_bytes.map_or(16.0, |bytes| bytes as f64 / 1024f64.powi(3)),
            available_ram_gb: None,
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
}

impl ServerError {
    pub fn new(status: u16, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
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

fn executable_names(name: &str) -> Vec<String> {
    if cfg!(windows) && Path::new(name).extension().is_none() {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            name.to_string(),
        ]
    } else {
        vec![name.to_string()]
    }
}

pub fn find_on_path(name: &str, path_var: Option<&str>) -> Option<PathBuf> {
    let path_var = path_var?;
    std::env::split_paths(path_var)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            executable_names(name)
                .into_iter()
                .map(move |file| dir.join(file))
        })
        .find(|candidate| candidate.is_file())
}

fn windows_candidates(binary: &str, env: EnvLookup<'_>) -> Vec<PathBuf> {
    let local = env("LOCALAPPDATA").filter(|value| !value.is_empty());
    let program_files = env("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    let mut out = Vec::new();
    match binary {
        "ollama" => {
            if let Some(local) = &local {
                out.push(
                    Path::new(local)
                        .join("Programs")
                        .join("Ollama")
                        .join("ollama.exe"),
                );
            }
            out.push(Path::new(&program_files).join("Ollama").join("ollama.exe"));
        }
        "lms" => {
            let tail = ["resources", "app", ".webpack", "lms.exe"];
            if let Some(local) = &local {
                out.push(tail.iter().fold(
                    Path::new(local).join("Programs").join("LM Studio"),
                    |acc, part| acc.join(part),
                ));
            }
            out.push(
                tail.iter()
                    .fold(Path::new(&program_files).join("LM Studio"), |acc, part| {
                        acc.join(part)
                    }),
            );
        }
        "llama-server" => {
            if let Some(local) = &local {
                out.push(
                    Path::new(local)
                        .join("Microsoft")
                        .join("WinGet")
                        .join("Links")
                        .join("llama-server.exe"),
                );
            }
        }
        _ => {}
    }
    out
}

pub struct Binaries<'a> {
    pub home: &'a Path,
    pub env: EnvLookup<'a>,
}

impl Binaries<'_> {
    fn local(&self, name: &str) -> Option<PathBuf> {
        find_on_path(name, (self.env)("PATH").as_deref()).or_else(|| {
            cfg!(windows)
                .then(|| windows_candidates(name, self.env))
                .unwrap_or_default()
                .into_iter()
                .find(|candidate| candidate.is_file())
        })
    }

    fn first_existing(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
        candidates.into_iter().find(|candidate| candidate.is_file())
    }

    pub fn ollama(&self) -> Option<PathBuf> {
        self.local("ollama")
    }

    pub fn lms(&self) -> Option<PathBuf> {
        self.local("lms").or_else(|| {
            Self::first_existing([PathBuf::from(
                "/Applications/LM Studio.app/Contents/Resources/app/.webpack/lms",
            )])
        })
    }

    pub fn llama_server(&self) -> Option<PathBuf> {
        self.local("llama-server")
    }

    pub fn vllm(&self) -> Option<PathBuf> {
        self.local("vllm").or_else(|| {
            Self::first_existing([self.home.join(".venv-vllm-metal").join("bin").join("vllm")])
        })
    }

    pub fn vllm_metal_python(&self) -> Option<PathBuf> {
        Self::first_existing([self
            .home
            .join(".venv-vllm-metal")
            .join("bin")
            .join("python")])
    }

    pub fn omlx(&self) -> Option<PathBuf> {
        self.local("omlx").or_else(|| {
            Self::first_existing([
                PathBuf::from("/opt/homebrew/bin/omlx"),
                PathBuf::from("/opt/homebrew/opt/omlx/bin/omlx"),
                self.home.join(".omlx").join("bin").join("omlx"),
            ])
        })
    }

    pub fn installed(&self, engine: &str, mlx_runtime_ready: bool) -> bool {
        match engine {
            "local_mlx" => mlx_runtime_ready,
            "omlx" => self.omlx().is_some(),
            "ollama" => self.ollama().is_some(),
            "vllm" => self.vllm_metal_python().is_some() || self.vllm().is_some(),
            "lmstudio" => self.lms().is_some() || Path::new("/Applications/LM Studio.app").exists(),
            "llamacpp" => self.llama_server().is_some(),
            "openai" | "openrouter" | "groq" | "together" | "xai" => true,
            _ => false,
        }
    }
}

pub fn llamacpp_args(
    model_file: &Path,
    alias: &str,
    mmproj: Option<&Path>,
    ram_gb: f64,
    env: EnvLookup<'_>,
) -> Vec<String> {
    let ctx = env("LATTICEAI_LLAMACPP_CTX_SIZE")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            if ram_gb >= 48.0 {
                "32768"
            } else if ram_gb >= 24.0 {
                "16384"
            } else {
                "8192"
            }
            .to_string()
        });
    let gpu_layers = env("LATTICEAI_LLAMACPP_GPU_LAYERS")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "auto".into());
    let mut args: Vec<String> = vec![
        "-m".into(),
        model_file.to_string_lossy().into_owned(),
        "--alias".into(),
        alias.into(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        "8080".into(),
        "-ngl".into(),
        gpu_layers,
        "-c".into(),
        ctx,
        "-fa".into(),
        "on".into(),
        "--cache-type-k".into(),
        "q8_0".into(),
        "--cache-type-v".into(),
        "q8_0".into(),
    ];
    if let Some(mmproj) = mmproj {
        args.push("--mmproj".into());
        args.push(mmproj.to_string_lossy().into_owned());
    }
    args
}

pub fn omlx_args(port: u16, host: &HostFacts, home: &Path, env: EnvLookup<'_>) -> Vec<String> {
    let model_size_gb = 16.1;
    let ram = host.ram_gb;
    let available = host.available_ram_gb.unwrap_or(ram * 0.75);
    let tight = ram < 32.0 || available < model_size_gb + 2.0;
    let pick = |key: &str| {
        env(key)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let guard = pick("LATTICEAI_OMLX_MEMORY_GUARD")
        .map(|value| value.to_ascii_lowercase())
        .filter(|value| matches!(value.as_str(), "off" | "safe" | "balanced" | "aggressive"))
        .unwrap_or_else(|| if tight { "safe" } else { "balanced" }.into());
    let hot = pick("LATTICEAI_OMLX_HOT_CACHE_MAX_SIZE").unwrap_or_else(|| {
        if ram < 32.0 || available < model_size_gb + 0.5 {
            "0"
        } else if tight {
            "1GB"
        } else if ram >= 48.0 {
            "4GB"
        } else {
            "2GB"
        }
        .into()
    });
    let concurrent = pick("LATTICEAI_OMLX_MAX_CONCURRENT_REQUESTS").unwrap_or_else(|| {
        if tight && ram >= 24.0 && host.available_ram_gb.is_some() {
            "1"
        } else if ram >= 48.0 {
            "4"
        } else {
            "2"
        }
        .into()
    });
    let ssd_dir = pick("LATTICEAI_OMLX_PAGED_SSD_CACHE_DIR").unwrap_or_else(|| {
        home.join(".omlx")
            .join("kv-cache")
            .to_string_lossy()
            .into_owned()
    });
    let ssd_max = pick("LATTICEAI_OMLX_PAGED_SSD_CACHE_MAX_SIZE").unwrap_or_else(|| "32GB".into());
    let blocks = pick("LATTICEAI_OMLX_INITIAL_CACHE_BLOCKS").unwrap_or_else(|| "128".into());
    [
        "serve",
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--headless",
        "--hf-cache",
        "--memory-guard",
        &guard,
        "--hot-cache-max-size",
        &hot,
        "--paged-ssd-cache-dir",
        &ssd_dir,
        "--paged-ssd-cache-max-size",
        &ssd_max,
        "--max-concurrent-requests",
        &concurrent,
        "--initial-cache-blocks",
        &blocks,
    ]
    .iter()
    .map(|item| item.to_string())
    .collect()
}

pub fn lmstudio_native_base(env: EnvLookup<'_>) -> String {
    let base = endpoint("lmstudio", env, None)
        .map(|endpoint| endpoint.base_url)
        .unwrap_or_else(|| "http://localhost:1234/v1".into());
    base.strip_suffix("/v1").map(str::to_string).unwrap_or(base)
}

fn lmstudio_auth(env: EnvLookup<'_>) -> String {
    format!(
        "Bearer {}",
        env("LMSTUDIO_API_KEY")
            .filter(|key| !key.is_empty())
            .unwrap_or_else(|| "lmstudio".into())
    )
}

fn candidate_keys(model: &str) -> Vec<String> {
    let raw = model.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let slug = raw
        .rsplit('/')
        .next()
        .unwrap_or(raw)
        .to_ascii_lowercase()
        .replace("-gguf", "")
        .replace("-awq", "");
    let parts: Vec<&str> = slug.split('-').filter(|part| !part.is_empty()).collect();
    let mut out = vec![raw.to_ascii_lowercase(), slug.clone()];
    if !parts.is_empty() {
        out.push(parts[..parts.len().min(4)].join("-"));
    }
    let mut seen = Vec::new();
    for item in out {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    seen
}

pub fn find_lmstudio_key(model: &str, models: &[Value]) -> Option<String> {
    let keys = candidate_keys(model);
    let mut exact = None;
    let mut fuzzy = None;
    for item in models {
        let key = item
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let display = item
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let lowered = key.to_ascii_lowercase();
        if keys.contains(&lowered) {
            exact.get_or_insert(key);
            continue;
        }
        if keys.iter().any(|candidate| {
            !candidate.is_empty()
                && (lowered.contains(candidate.as_str()) || display.contains(candidate.as_str()))
        }) {
            fuzzy.get_or_insert(key);
        }
    }
    exact.or(fuzzy)
}

type LmStudioCache = Arc<Mutex<Option<(Instant, Vec<Value>)>>>;

#[derive(Clone)]
pub struct ServerManager {
    client: reqwest::Client,
    processes: Arc<Mutex<BTreeMap<String, Child>>>,
    lmstudio_cache: LmStudioCache,
}

impl ServerManager {
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            processes: Arc::new(Mutex::new(BTreeMap::new())),
            lmstudio_cache: Arc::new(Mutex::new(None)),
        }
    }

    async fn get_json(&self, url: &str, auth: Option<&str>, timeout: Duration) -> Option<Value> {
        let mut request = self.client.get(url).timeout(timeout);
        if let Some(auth) = auth {
            request = request.header(reqwest::header::AUTHORIZATION, auth);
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
        let base = endpoint("ollama", env, None)
            .map(|endpoint| endpoint.base_url)
            .unwrap_or_else(|| "http://localhost:11434/v1".into());
        let root = base
            .trim_end_matches('/')
            .trim_end_matches("/v1")
            .to_string();
        self.get_json(&format!("{root}/api/tags"), None, Duration::from_secs(5))
            .await
            .and_then(|payload| payload.get("models").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_string))
            .collect()
    }

    pub(crate) async fn spawn(
        &self,
        label: &str,
        program: &Path,
        args: &[String],
    ) -> Result<(), ServerError> {
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(false)
            .spawn()
            .map_err(|error| ServerError::new(500, format!("{label} 서버 시작 실패: {error}")))?;
        self.processes.lock().await.insert(label.to_string(), child);
        Ok(())
    }

    async fn reap(&self, label: &str) -> Result<bool, ServerError> {
        let Some(mut child) = self.processes.lock().await.remove(label) else {
            return Ok(false);
        };
        if child.try_wait().ok().flatten().is_some() {
            return Ok(false);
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
        self.reap(label).await
    }

    pub async fn stop(&self, label: &str) {
        let _ = self.reap(label).await;
    }

    pub async fn stop_all(&self) {
        let labels: Vec<String> = self.processes.lock().await.keys().cloned().collect();
        for label in labels {
            let _ = self.reap(&label).await;
        }
    }

    pub async fn ensure_ollama(&self, binaries: &Binaries<'_>) -> Result<(), ServerError> {
        let binary = binaries
            .ollama()
            .ok_or_else(|| ServerError::new(400, "Ollama가 설치되지 않았습니다."))?;
        if self.ollama_alive(binaries.env).await {
            return Ok(());
        }
        self.spawn("ollama", &binary, &["serve".into()]).await?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if self.ollama_alive(binaries.env).await {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(ServerError::new(
            500,
            "Ollama 서버를 자동으로 시작하지 못했습니다.",
        ))
    }

    async fn ollama_alive(&self, env: EnvLookup<'_>) -> bool {
        let base = endpoint("ollama", env, None)
            .map(|endpoint| endpoint.base_url)
            .unwrap_or_else(|| "http://localhost:11434/v1".into());
        let root = base
            .trim_end_matches('/')
            .trim_end_matches("/v1")
            .to_string();
        self.get_json(&format!("{root}/api/tags"), None, Duration::from_secs(3))
            .await
            .is_some()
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
        self.spawn("lmstudio", &cli, &["server".into(), "start".into()])
            .await?;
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
            .header(reqwest::header::AUTHORIZATION, auth)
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
                &json!({"model": key, "context_length": 4096}),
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

    pub async fn ensure_llamacpp(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        model_dir: &Path,
        ram_gb: f64,
    ) -> Result<(), ServerError> {
        let env = binaries.env;
        let served = self.served_models("llamacpp", env).await;
        if served.iter().any(|item| item == model) {
            return Ok(());
        }
        if !self.reap("llamacpp").await? && !served.is_empty() {
            return Err(ServerError::new(
                409,
                "다른 llama.cpp 서버가 이미 실행 중입니다. 현재 서버를 종료한 뒤 다시 시도하세요.",
            ));
        }
        let binary = binaries
            .llama_server()
            .ok_or_else(|| ServerError::new(400, "llama.cpp가 설치되지 않았습니다."))?;
        let (gguf, mmproj) = super::hf::preferred_gguf(model_dir)
            .ok_or_else(|| ServerError::new(500, "다운로드된 GGUF 파일을 찾지 못했습니다."))?;
        let args = llamacpp_args(&gguf, model, mmproj.as_deref(), ram_gb, env);
        self.spawn("llamacpp", &binary, &args).await?;
        if !self
            .wait_for_model("llamacpp", Some(model), Duration::from_secs(45), env)
            .await
        {
            return Err(ServerError::new(
                500,
                "llama.cpp 서버가 모델을 자동 로드하지 못했습니다.",
            ));
        }
        Ok(())
    }

    pub async fn ensure_vllm(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        model_dir: Option<&Path>,
    ) -> Result<(), ServerError> {
        let env = binaries.env;
        let served = self.served_models("vllm", env).await;
        if served.iter().any(|item| item == model) {
            return Ok(());
        }
        let metal = binaries.vllm_metal_python();
        let binary = binaries.vllm();
        if metal.is_none() && binary.is_none() {
            return Err(ServerError::new(400, "vLLM runtime이 설치되지 않았습니다."));
        }
        if !self.reap("vllm").await? && !served.is_empty() {
            return Err(ServerError::new(
                409,
                "다른 vLLM 서버가 이미 실행 중입니다. 현재 서버를 종료한 뒤 다시 시도하세요.",
            ));
        }
        let host_args = ["--host", "127.0.0.1", "--port", "8000"].map(str::to_string);
        let (program, args) = match (metal, binary, model_dir) {
            (Some(python), _, _) => (
                python,
                [
                    vec![
                        "-m".into(),
                        "vllm_metal.server".into(),
                        "--model".into(),
                        model.into(),
                    ],
                    host_args.to_vec(),
                ]
                .concat(),
            ),
            (None, Some(binary), Some(dir)) => (
                binary,
                [
                    vec![
                        "serve".into(),
                        dir.to_string_lossy().into_owned(),
                        "--served-model-name".into(),
                        model.into(),
                    ],
                    host_args.to_vec(),
                ]
                .concat(),
            ),
            _ => return Err(ServerError::new(500, "vLLM 모델 파일을 찾지 못했습니다.")),
        };
        self.spawn("vllm", &program, &args).await?;
        if !self
            .wait_for_model("vllm", Some(model), Duration::from_secs(90), env)
            .await
        {
            return Err(ServerError::new(
                500,
                "vLLM 서버가 모델을 자동 로드하지 못했습니다.",
            ));
        }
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
        let port = reqwest::Url::parse(&base)
            .ok()
            .and_then(|url| url.port())
            .unwrap_or(8000);
        if self.running("omlx").await.is_none() && served.is_empty() {
            self.spawn("omlx", &binary, &omlx_args(port, host, binaries.home, env))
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
mod tests;
