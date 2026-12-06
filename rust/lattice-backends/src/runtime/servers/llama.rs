use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::process::Command;

use super::{Binaries, ServerError, ServerManager};
use crate::runtime::fit_launch::{
    catalog_recommendations, constrain_to_ram, fit_request, plan_on_device,
};
use crate::runtime::fit_planner::{FitEngine, FitPlan};
use crate::runtime::llama_server::args::{resolve_speculative, GpuLayers};
use crate::runtime::llama_server::{
    self, compile, EngineLog, LlamaServerPlan, PinnedCandidate, ServerFeatures, LOG_CAP_BYTES,
};
use crate::runtime::providers::EnvLookup;
use lattice_model_manifest as manifest;

pub const LABEL: &str = "llamacpp";
pub const BASE_URL_ENV: &str = "LLAMACPP_BASE_URL";
pub const API_KEY_ENV: &str = "LLAMACPP_API_KEY";
pub const READY_TIMEOUT_ENV: &str = "LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS";
const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(600);
const READY_POLL: Duration = Duration::from_millis(250);
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

type EnvPairs = Vec<(String, String)>;

#[derive(Clone, Default)]
pub struct PublishedEndpoints {
    entries: Arc<RwLock<BTreeMap<String, EnvPairs>>>,
}

impl PublishedEndpoints {
    pub fn get(&self, name: &str) -> Option<String> {
        let entries = self
            .entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries
            .values()
            .flatten()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }

    pub fn publish(&self, label: &str, values: EnvPairs) {
        self.entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(label.to_string(), values);
    }

    pub fn withdraw(&self, label: &str) {
        self.entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(label);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlamaBinary {
    Pinned(PinnedCandidate),
    External(PathBuf),
}

impl Binaries<'_> {
    pub fn pinned_llama_server(&self) -> Option<PinnedCandidate> {
        let pin = llama_server::pin().ok()?;
        let target = llama_server::target_name(std::env::consts::OS, std::env::consts::ARCH)?;
        let root = llama_server::engine_root(self.home, self.env);
        llama_server::locate(&root, target, &pin)
    }

    pub fn llama_server_source(&self) -> Option<LlamaBinary> {
        self.pinned_llama_server()
            .map(LlamaBinary::Pinned)
            .or_else(|| self.local("llama-server").map(LlamaBinary::External))
    }
}

pub fn random_key() -> Result<String, ServerError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| ServerError::new(500, format!("엔진 인증 키 생성 실패: {error}")))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn free_loopback_port() -> Result<u16, ServerError> {
    std::net::TcpListener::bind((llama_server::args::LOOPBACK, 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|error| ServerError::new(500, format!("엔진 포트를 확보하지 못했습니다: {error}")))
}

pub fn ready_timeout(value: Option<String>) -> Duration {
    value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map_or(DEFAULT_READY_TIMEOUT, Duration::from_secs)
}

async fn command_text(binary: &Path, flag: &str) -> Result<String, ServerError> {
    let run = Command::new(binary)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(PROBE_TIMEOUT, run)
        .await
        .map_err(|_| ServerError::new(500, format!("{} {flag} 응답 시간 초과", binary.display())))?
        .map_err(|error| {
            ServerError::new(
                500,
                format!("{} {flag} 실행 실패: {error}", binary.display()),
            )
        })?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(text)
}

pub fn parse_version(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("version:"))
        .map(|rest| rest.trim().to_string())
        .filter(|value| !value.is_empty())
}

struct ResolvedBinary {
    path: PathBuf,
    features: ServerFeatures,
    provenance: Value,
}

async fn resolve(source: LlamaBinary) -> Result<ResolvedBinary, ServerError> {
    let pin = llama_server::pin().map_err(|error| ServerError::new(500, error.to_string()))?;
    match source {
        LlamaBinary::Pinned(candidate) => {
            let target = llama_server::target_name(std::env::consts::OS, std::env::consts::ARCH)
                .ok_or_else(|| {
                    ServerError::new(500, "이 플랫폼용 고정 llama-server 빌드가 없습니다.")
                })?;
            let verified =
                tokio::task::spawn_blocking(move || llama_server::verify(&candidate, &pin, target))
                    .await
                    .map_err(|error| ServerError::new(500, error.to_string()))?
                    .map_err(|error| {
                        ServerError::new(
                            500,
                            format!(
                                "고정 llama-server 빌드 검증에 실패해 실행하지 않습니다: {error}"
                            ),
                        )
                    })?;
            Ok(ResolvedBinary {
                features: ServerFeatures::from_options(verified.manifest.options.iter().cloned()),
                provenance: json!({
                    "source": "pinned",
                    "binary": verified.binary,
                    "revision": verified.manifest.revision,
                    "version": verified.manifest.version,
                    "sha256": verified.manifest.sha256,
                }),
                path: verified.binary,
            })
        }
        LlamaBinary::External(path) => {
            let help = command_text(&path, "--help").await?;
            let version =
                parse_version(&command_text(&path, "--version").await.unwrap_or_default());
            let matches_pin = version
                .as_deref()
                .is_some_and(|value| pin.matches_version(value));
            Ok(ResolvedBinary {
                features: ServerFeatures::from_help(&help),
                provenance: json!({
                    "source": "external",
                    "binary": path,
                    "version": version,
                    "pinned_revision": pin.short_revision(),
                    "matches_pin": matches_pin,
                }),
                path,
            })
        }
    }
}

fn apply_env_overrides(plan: &mut LlamaServerPlan, env: EnvLookup<'_>) {
    let read = |key: &str| env(key).filter(|value| !value.trim().is_empty());
    if let Some(ctx) = read("LATTICEAI_LLAMACPP_CTX")
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|&value| value > 0)
    {
        plan.ctx_tokens = ctx;
    }
    if let Some(layers) = read("LATTICEAI_LLAMACPP_GPU_LAYERS").and_then(|v| GpuLayers::parse(&v)) {
        plan.gpu_layers = layers;
    }
    if let Some(moe) = read("LATTICEAI_LLAMACPP_N_CPU_MOE").and_then(|v| v.trim().parse().ok()) {
        plan.n_cpu_moe = Some(moe);
    }
    plan.speculative = resolve_speculative(plan.speculative.take(), env);
}

pub(crate) fn plan_llama_launch(
    hw: lattice_sys::HardwareProfile,
    model_dir: &Path,
    model: &str,
    ram_gb: f64,
    port: u16,
    env: EnvLookup<'_>,
) -> Result<(LlamaServerPlan, Option<FitPlan>), ServerError> {
    let (hw, budget_bytes) = constrain_to_ram(hw, ram_gb);
    let (gguf, mmproj) = crate::runtime::hf::preferred_gguf_for_budget(model_dir, budget_bytes)
        .ok_or_else(|| ServerError::new(500, "다운로드된 GGUF 파일을 찾지 못했습니다."))?;
    let detected_lora = crate::runtime::hf::companion_lora(model_dir);
    match manifest::inspect_artifact(&gguf, "") {
        Ok(artifact) => {
            let request = fit_request(
                FitEngine::LlamaCpp,
                budget_bytes,
                catalog_recommendations(LABEL, ram_gb, model),
            );
            match plan_on_device(&hw, &artifact, &request) {
                Ok(fit) => {
                    let mut plan = fit.to_llama_server_plan(gguf, model, port, mmproj);
                    plan.lora =
                        crate::runtime::llama_server::args::resolve_lora(detected_lora, env);
                    apply_env_overrides(&mut plan, env);
                    Ok((plan, Some(fit)))
                }
                Err(refusal) => Err(ServerError::structured(
                    refusal.status(),
                    refusal.explanation.ko.clone(),
                    refusal.detail(),
                )),
            }
        }
        Err(_) => {
            let mut plan =
                LlamaServerPlan::from_environment(gguf, model, mmproj, ram_gb, port, env);
            plan.lora = crate::runtime::llama_server::args::resolve_lora(detected_lora, env);
            Ok((plan, None))
        }
    }
}

impl ServerManager {
    pub fn published(&self) -> PublishedEndpoints {
        self.published.clone()
    }

    pub async fn ensure_llamacpp(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        model_dir: &Path,
        ram_gb: f64,
    ) -> Result<Value, ServerError> {
        let env = binaries.env;
        if self
            .served_models(LABEL, env)
            .await
            .iter()
            .any(|item| item == model)
        {
            return Ok(json!({"reused": true}));
        }
        self.reap(LABEL).await?;
        let source = binaries
            .llama_server_source()
            .ok_or_else(|| ServerError::new(400, "llama.cpp가 설치되지 않았습니다."))?;
        let binary = resolve(source).await?;
        let port = free_loopback_port()?;
        let key = random_key()?;
        let (plan, fit_plan) = plan_llama_launch(
            self.hardware_profile(model_dir).await,
            model_dir,
            model,
            ram_gb,
            port,
            env,
        )?;
        let compiled = compile(&plan, &binary.features).map_err(|error| {
            ServerError::new(
                500,
                format!("llama.cpp 실행 계획을 이 빌드에 맞출 수 없습니다: {error}"),
            )
        })?;
        let log = match &self.log_dir {
            Some(dir) => Some(
                EngineLog::create(&dir.join("llama-server.log"), LOG_CAP_BYTES)
                    .await
                    .map_err(|error| {
                        ServerError::new(500, format!("엔진 로그를 열지 못했습니다: {error}"))
                    })?,
            ),
            None => None,
        };
        let mut command = Command::new(&binary.path);
        command
            .args(&compiled.args)
            .env("LLAMA_API_KEY", &key)
            .stdin(Stdio::null())
            .kill_on_drop(false);
        if log.is_some() {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        } else {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
        let mut child = command
            .spawn()
            .map_err(|error| ServerError::new(500, format!("llamacpp 서버 시작 실패: {error}")))?;
        if let Some(log) = &log {
            if let Some(stdout) = child.stdout.take() {
                log.drain(stdout);
            }
            if let Some(stderr) = child.stderr.take() {
                log.drain(stderr);
            }
        }
        self.processes.lock().await.insert(LABEL.to_string(), child);
        let origin = format!("http://{}:{port}", llama_server::args::LOOPBACK);
        if let Err(error) = self
            .wait_llamacpp_ready(
                &origin,
                &key,
                ready_timeout(env(READY_TIMEOUT_ENV)),
                log.as_ref(),
            )
            .await
        {
            let _ = self.reap(LABEL).await;
            return Err(error);
        }
        self.published.publish(
            LABEL,
            vec![
                (BASE_URL_ENV.to_string(), format!("{origin}/v1")),
                (API_KEY_ENV.to_string(), key),
            ],
        );
        Ok(json!({
            "engine": binary.provenance,
            "port": port,
            "plan": plan,
            "fit_plan": fit_plan,
            "explanation": fit_plan.as_ref().map(|fit| &fit.explanation),
            "args": compiled.args,
            "dropped": compiled.dropped,
            "log": log.as_ref().map(|log| log.path().to_path_buf()),
        }))
    }

    async fn wait_llamacpp_ready(
        &self,
        origin: &str,
        key: &str,
        timeout: Duration,
        log: Option<&EngineLog>,
    ) -> Result<(), ServerError> {
        let deadline = Instant::now() + timeout;
        let url = format!("{origin}/health");
        loop {
            let exited = {
                let mut processes = self.processes.lock().await;
                match processes.get_mut(LABEL) {
                    Some(child) => child
                        .try_wait()
                        .ok()
                        .flatten()
                        .map(|status| status.to_string()),
                    None => Some("missing".into()),
                }
            };
            if let Some(status) = exited {
                let tail = match log {
                    Some(log) => log.tail().await,
                    None => String::new(),
                };
                return Err(ServerError::new(
                    500,
                    format!(
                        "llama.cpp 서버가 모델을 로드하는 중 종료되었습니다({status}). {}",
                        tail.trim()
                    ),
                ));
            }
            let healthy = self
                .client
                .get(&url)
                .bearer_auth(key)
                .timeout(Duration::from_secs(2))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success());
            if healthy {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(ServerError::new(
                    504,
                    format!(
                        "llama.cpp 서버가 {}초 안에 준비되지 않았습니다.",
                        timeout.as_secs()
                    ),
                ));
            }
            tokio::time::sleep(READY_POLL).await;
        }
    }
}
