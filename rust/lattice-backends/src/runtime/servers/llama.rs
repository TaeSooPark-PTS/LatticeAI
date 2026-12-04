use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use lattice_harness_api::actionable::RecommendedModel;
use serde_json::{json, Value};
use tokio::process::Command;

use super::{Binaries, ServerError, ServerManager};
use crate::runtime::catalog;
use crate::runtime::fit_planner::{FitPlan, FitPlanner, FitRequest, UserPreference, WorkloadKind};
use crate::runtime::llama_server::args::{GpuLayers, Speculative};
use crate::runtime::llama_server::{
    self, compile, EngineLog, LlamaServerPlan, PinnedCandidate, ServerFeatures, LOG_CAP_BYTES,
};
use crate::runtime::manifest;
use crate::runtime::providers::EnvLookup;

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

fn catalog_recommendations(ram_gb: f64, current_model: &str) -> Vec<RecommendedModel> {
    let limit = if ram_gb.is_finite() && ram_gb > 0.0 {
        ram_gb
    } else {
        16.0
    };
    let current_lower = current_model.to_ascii_lowercase();
    catalog::engine_models("llamacpp")
        .into_iter()
        .filter_map(|entry| {
            let id = entry.get("id")?.as_str()?.to_string();
            if id.to_ascii_lowercase().contains(&current_lower) {
                return None;
            }
            let min_ram = entry
                .get("hardware")
                .and_then(|hw| hw.get("min_ram_gb"))
                .and_then(Value::as_f64)
                .unwrap_or(8.0);
            if min_ram > limit {
                return None;
            }
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let license = entry
                .get("license")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(RecommendedModel {
                id,
                name,
                size_hint: format!("min {min_ram:.0} GiB RAM"),
                kind: "local_llm".into(),
                size_bytes: 0,
                license,
            })
        })
        .take(3)
        .collect()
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
    if let Some(draft) = read("LATTICEAI_LLAMACPP_DRAFT_MODEL") {
        plan.speculative = Some(Speculative::Draft {
            model: PathBuf::from(draft.trim()),
            max_tokens: 16,
            min_tokens: 0,
        });
    }
}

pub(crate) fn plan_llama_launch(
    mut hw: lattice_sys::HardwareProfile,
    model_dir: &Path,
    model: &str,
    ram_gb: f64,
    port: u16,
    env: EnvLookup<'_>,
) -> Result<(LlamaServerPlan, Option<FitPlan>), ServerError> {
    if ram_gb.is_finite() && ram_gb > 0.0 {
        let requested_bytes = (ram_gb * 1024f64.powi(3)) as u64;
        if requested_bytes > 0 && requested_bytes < hw.memory.total {
            hw.memory.total = requested_bytes;
            let cap = requested_bytes.saturating_mul(3) / 4;
            hw.memory.available = hw.memory.available.map(|avail| avail.min(cap));
            hw.memory.gpu_working_set_limit =
                hw.memory.gpu_working_set_limit.map(|limit| limit.min(cap));
        }
    }
    let budget_bytes =
        lattice_resource::MemoryBudgetPlan::compute(&hw.memory, 0).model_budget_bytes;
    let (gguf, mmproj) = crate::runtime::hf::preferred_gguf_for_budget(model_dir, budget_bytes)
        .ok_or_else(|| ServerError::new(500, "다운로드된 GGUF 파일을 찾지 못했습니다."))?;
    match manifest::inspect_artifact(&gguf, "") {
        Ok(artifact) => {
            let request = FitRequest {
                model_budget_bytes: budget_bytes,
                workload: WorkloadKind::Agent,
                preference: UserPreference::Balanced,
                p95_prompt_tokens: None,
                pressure_level: 0,
                recommendations: catalog_recommendations(ram_gb, model),
            };
            match FitPlanner::plan(&hw, &artifact, &request) {
                Ok(fit) => {
                    let mut plan = fit.to_llama_server_plan(gguf, model, port, mmproj);
                    apply_env_overrides(&mut plan, env);
                    Ok((plan, Some(fit)))
                }
                Err(refusal) => Err(ServerError::structured(
                    422,
                    refusal.explanation.ko.clone(),
                    json!({
                        "error": refusal.error,
                        "explanation": refusal.explanation,
                    }),
                )),
            }
        }
        Err(_) => Ok((
            LlamaServerPlan::from_environment(gguf, model, mmproj, ram_gb, port, env),
            None,
        )),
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
            (self.hardware)(model_dir),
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
