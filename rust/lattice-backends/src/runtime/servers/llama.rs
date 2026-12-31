use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use lattice_egress::child::{confine, ChildReach};
use serde_json::{json, Value};
use tokio::process::Command;

use super::llama_mmproj::{
    is_projector_failure, MmprojCompatCache, MmprojVerdict, MultimodalStatus,
};
use super::slot_files::{server_slots, SlotFiles};
use super::{Binaries, ServerError, ServerManager};
use crate::runtime::fit_launch::{
    catalog_recommendations, constrain_to_ram, fit_request, plan_on_device,
};
use crate::runtime::fit_planner::{CompanionBudget, FitEngine, FitPlan, FitRequest};
use crate::runtime::hf_gguf::{select_gguf_bundle_for_budget, GgufSelection};
use crate::runtime::llama_server::args::{
    resolve_lora, resolve_speculative, supports_dflash2, GpuLayers,
};
use crate::runtime::llama_server::{
    self, compile, CompiledArgs, EngineLog, LlamaServerPlan, PinnedCandidate, ServerFeatures,
    LOG_CAP_BYTES,
};
use crate::runtime::providers::EnvLookup;
use lattice_base::resource::kv::ServerSlots;
use lattice_base::resource::{DraftGain, EcoScheduler};
use lattice_model_manifest as manifest;

pub const LABEL: &str = "llamacpp";
pub const BASE_URL_ENV: &str = "LLAMACPP_BASE_URL";
pub const API_KEY_ENV: &str = "LLAMACPP_API_KEY";
pub const READY_TIMEOUT_ENV: &str = "LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS";
const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(600);
const READY_POLL: Duration = Duration::from_millis(250);
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const ERROR_TAIL_BYTES: usize = 4096;

type EnvPairs = Vec<(String, String)>;

#[derive(Default)]
struct PublishedEntry {
    values: EnvPairs,
    slots: Option<ServerSlots>,
}

#[derive(Clone, Default)]
pub struct PublishedEndpoints {
    entries: Arc<RwLock<BTreeMap<String, PublishedEntry>>>,
}

impl PublishedEndpoints {
    pub fn get(&self, name: &str) -> Option<String> {
        let entries = self
            .entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries
            .values()
            .flat_map(|entry| &entry.values)
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }

    /// The slots of the server that answers at `base_url`, when this program started that server
    /// and so knows how many it has.
    pub fn slots(&self, base_url: &str) -> Option<ServerSlots> {
        let entries = self
            .entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries
            .values()
            .find(|entry| entry.values.iter().any(|(_, value)| value == base_url))
            .and_then(|entry| entry.slots.clone())
    }

    pub fn publish(&self, label: &str, values: EnvPairs) {
        self.publish_with_slots(label, values, None);
    }

    pub fn publish_with_slots(&self, label: &str, values: EnvPairs, slots: Option<ServerSlots>) {
        self.entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(label.to_string(), PublishedEntry { values, slots });
    }

    /// Nobody gets the slots of the server from here any more. They are returned to be saved.
    pub fn withdraw(&self, label: &str) -> Option<ServerSlots> {
        self.entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(label)?
            .slots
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
    let run = Command::from(confine(binary, [flag], ChildReach::Nothing))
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

pub(super) struct ResolvedBinary {
    pub path: PathBuf,
    pub features: ServerFeatures,
    provenance: Value,
    pub facts: EngineFacts,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EngineFacts {
    pub kind: &'static str,
    pub version: Option<String>,
    pub build: String,
    pub supports_dflash2: bool,
}

impl EngineFacts {
    fn pinned(manifest: &llama_server::BuildManifest, build: u32) -> Self {
        Self {
            kind: "pinned",
            version: Some(manifest.version.clone()),
            build: format!("{build}:{}", manifest.revision),
            supports_dflash2: supports_dflash2(&manifest.features()),
        }
    }
}

pub(super) async fn resolve(source: LlamaBinary) -> Result<ResolvedBinary, ServerError> {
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
            let build = llama_server::pin().map_or(0, |pin| pin.build);
            Ok(ResolvedBinary {
                features: verified.manifest.features(),
                facts: EngineFacts::pinned(&verified.manifest, build),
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
            let features = ServerFeatures::from_help(&help);
            Ok(ResolvedBinary {
                facts: EngineFacts {
                    kind: "external",
                    build: version.clone().unwrap_or_else(|| "unknown".into()),
                    version: version.clone(),
                    supports_dflash2: supports_dflash2(&features),
                },
                features,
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

/// Whether the power state and the free memory leave room for a draft model beside the main one.
/// Nothing has measured this pair yet, so on battery the draft stays off.
pub(crate) fn drafting_pays() -> bool {
    EcoScheduler::process().draft_ok(DraftGain::default())
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LaunchEngine<'a> {
    pub supports_dflash2: bool,
    pub build: &'a str,
    pub mmproj_cache: Option<&'a MmprojCompatCache>,
}

pub(crate) struct LlamaBundle {
    pub found: GgufSelection,
    pub selection: GgufSelection,
    pub multimodal: MultimodalStatus,
    pub request: FitRequest,
    pub artifact: Option<manifest::ModelManifest>,
}

pub(crate) fn llama_bundle(
    model_dir: &Path,
    model: &str,
    ram_gb: f64,
    budget_bytes: u64,
    engine: &LaunchEngine<'_>,
    env: EnvLookup<'_>,
) -> Option<LlamaBundle> {
    let found = select_gguf_bundle_for_budget(model_dir, budget_bytes)?;
    let multimodal = match engine.mmproj_cache {
        Some(cache) => cache.status(found.mmproj.as_deref(), engine.build),
        None if found.mmproj.is_some() => MultimodalStatus::Unverified,
        None => MultimodalStatus::Absent,
    };
    let selection = GgufSelection {
        mmproj: found.mmproj.clone().filter(|_| !multimodal.blocks_mmproj()),
        dflash: found.dflash.clone().filter(|_| engine.supports_dflash2),
        lora: resolve_lora(found.lora.clone(), env),
        primary: found.primary.clone(),
    };
    let mut request = fit_request(
        FitEngine::LlamaCpp,
        budget_bytes,
        catalog_recommendations(LABEL, ram_gb, model),
    );
    request.companions =
        CompanionBudget::from_artifacts(selection.dflash.as_deref(), selection.mmproj.as_deref());
    let artifact = manifest::inspect_artifact(&selection.primary, "").ok();
    Some(LlamaBundle {
        found,
        selection,
        multimodal,
        request,
        artifact,
    })
}

pub(crate) fn plan_llama_launch(
    hw: lattice_sys::HardwareProfile,
    model_dir: &Path,
    model: &str,
    ram_gb: f64,
    port: u16,
    env: EnvLookup<'_>,
    engine: &LaunchEngine<'_>,
) -> Result<(LlamaServerPlan, Option<FitPlan>, MultimodalStatus), ServerError> {
    let (hw, budget_bytes) = constrain_to_ram(hw, ram_gb);
    let bundle = llama_bundle(model_dir, model, ram_gb, budget_bytes, engine, env)
        .ok_or_else(|| ServerError::new(500, "다운로드된 GGUF 파일을 찾지 못했습니다."))?;
    let Some(artifact) = &bundle.artifact else {
        let mut plan = LlamaServerPlan::from_environment(
            bundle.selection.primary.clone(),
            model,
            bundle.selection.mmproj.clone(),
            ram_gb,
            port,
            env,
        );
        plan.lora = bundle.selection.lora.clone();
        return Ok((plan, None, bundle.multimodal));
    };
    match plan_on_device(&hw, artifact, &bundle.request) {
        Ok(fit) => {
            let mut plan = fit.to_llama_server_bundle(&bundle.selection, model, port);
            apply_env_overrides(&mut plan, env);
            Ok((plan, Some(fit), bundle.multimodal))
        }
        Err(refusal) => Err(ServerError::structured(
            refusal.status(),
            refusal.explanation.ko.clone(),
            refusal.detail(),
        )),
    }
}

pub(super) struct Launch<'a> {
    pub binary: &'a Path,
    pub args: &'a [String],
    pub key: &'a str,
    pub port: u16,
}

pub(super) struct LaunchFailure {
    pub error: ServerError,
    pub(super) output: Option<String>,
}

fn speculative_report(plan: &LlamaServerPlan, compiled: &CompiledArgs) -> Value {
    let dropped: Vec<&llama_server::DroppedOption> = compiled
        .dropped
        .iter()
        .filter(|dropped| dropped.option.starts_with("speculative"))
        .collect();
    json!({
        "plan": plan.speculative,
        "active": plan.speculative.is_some() && dropped.is_empty(),
        "dropped": dropped,
    })
}

pub(super) fn compile_for(
    plan: &LlamaServerPlan,
    features: &ServerFeatures,
) -> Result<CompiledArgs, ServerError> {
    compile(plan, features).map_err(|error| {
        ServerError::new(
            500,
            format!("llama.cpp 실행 계획을 이 빌드에 맞출 수 없습니다: {error}"),
        )
    })
}

impl ServerManager {
    pub fn published(&self) -> PublishedEndpoints {
        self.published.clone()
    }

    fn remember_engine(&self, facts: &EngineFacts) {
        *self
            .engine_facts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(facts.clone());
    }

    pub fn llama_engine_facts(&self, binaries: &Binaries<'_>) -> Option<EngineFacts> {
        let cached = self
            .engine_facts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if cached.is_some() {
            return cached;
        }
        match binaries.llama_server_source()? {
            LlamaBinary::Pinned(candidate) => {
                let build = llama_server::pin().map_or(0, |pin| pin.build);
                llama_server::read_manifest(&candidate)
                    .ok()
                    .map(|manifest| EngineFacts::pinned(&manifest, build))
            }
            LlamaBinary::External(_) => Some(EngineFacts {
                kind: "external",
                version: None,
                build: "unknown".into(),
                supports_dflash2: false,
            }),
        }
    }

    pub async fn probe_llama_engine_facts(&self, binaries: &Binaries<'_>) -> Option<EngineFacts> {
        let cached = self
            .engine_facts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if cached.is_some() {
            return cached;
        }
        let source = binaries.llama_server_source()?;
        if let Ok(resolved) = resolve(source).await {
            self.remember_engine(&resolved.facts);
            return Some(resolved.facts);
        }
        self.llama_engine_facts(binaries)
    }

    pub(super) async fn engine_log(&self, name: &str) -> Result<EngineLog, ServerError> {
        match &self.log_dir {
            Some(dir) => EngineLog::create(&dir.join(name), LOG_CAP_BYTES)
                .await
                .map_err(|error| {
                    ServerError::new(500, format!("엔진 로그를 열지 못했습니다: {error}"))
                }),
            None => Ok(EngineLog::memory()),
        }
    }

    pub(super) async fn spawn_llamacpp(
        &self,
        label: &str,
        launch: Launch<'_>,
        log: &EngineLog,
        timeout: Duration,
    ) -> Result<String, Box<LaunchFailure>> {
        let Launch { key, port, .. } = launch;
        let confined = confine(launch.binary, launch.args, ChildReach::ThisMachine);
        let mut command = Command::from(confined);
        command
            .env("LLAMA_API_KEY", key)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| {
            Box::new(LaunchFailure {
                error: ServerError::new(500, format!("llamacpp 서버 시작 실패: {error}")),
                output: None,
            })
        })?;
        if let Some(stdout) = child.stdout.take() {
            log.drain(stdout);
        }
        if let Some(stderr) = child.stderr.take() {
            log.drain(stderr);
        }
        let origin = format!("http://{}:{port}", llama_server::args::LOOPBACK);
        self.wait_llamacpp_ready(&mut child, &origin, key, timeout, log)
            .await?;
        let mut processes = self.processes.lock().await;
        if processes.contains_key(label) {
            return Err(Box::new(LaunchFailure {
                error: ServerError::new(409, "Server already owned"),
                output: None,
            }));
        }
        processes.insert(label.to_owned(), child);
        Ok(origin)
    }

    pub async fn ensure_llamacpp(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        model_dir: &Path,
        ram_gb: f64,
    ) -> Result<Value, ServerError> {
        self.replace_llamacpp(binaries, model, model_dir, ram_gb, || {})
            .await
    }

    pub(crate) async fn replace_llamacpp(
        &self,
        binaries: &Binaries<'_>,
        model: &str,
        model_dir: &Path,
        ram_gb: f64,
        retire: impl FnOnce(),
    ) -> Result<Value, ServerError> {
        let _turn = self.server_turn(LABEL).await;
        let env = binaries.env;
        if self
            .served_models(LABEL, env)
            .await
            .iter()
            .any(|item| item == model)
        {
            return Ok(json!({"reused": true}));
        }
        retire();
        self.reap(LABEL).await?;
        let source = binaries
            .llama_server_source()
            .ok_or_else(|| ServerError::new(400, "llama.cpp가 설치되지 않았습니다."))?;
        let binary = resolve(source).await?;
        self.remember_engine(&binary.facts);
        let cache = self.mmproj_cache();
        let engine = LaunchEngine {
            supports_dflash2: binary.facts.supports_dflash2 && drafting_pays(),
            build: &binary.facts.build,
            mmproj_cache: cache.as_ref(),
        };
        let key = random_key()?;
        let probe_dir = if model_dir.is_file() {
            model_dir.parent().unwrap_or(model_dir)
        } else {
            model_dir
        };
        let (mut plan, fit_plan, mut multimodal) = plan_llama_launch(
            self.hardware_profile(probe_dir).await,
            model_dir,
            model,
            ram_gb,
            free_loopback_port()?,
            env,
            &engine,
        )?;
        let keeper = self.slot_keeper.get().cloned();
        plan.slot_folder = keeper.as_ref().map(|keeper| keeper.folder().to_path_buf());
        let mut compiled = compile_for(&plan, &binary.features)?;
        let log = self.engine_log("llama-server.log").await?;
        let timeout = ready_timeout(env(READY_TIMEOUT_ENV));
        let mut outcome = self
            .spawn_llamacpp(
                LABEL,
                Launch {
                    binary: &binary.path,
                    args: &compiled.args,
                    key: &key,
                    port: plan.port,
                },
                &log,
                timeout,
            )
            .await;
        if let (Err(failure), Some(mmproj)) = (&outcome, plan.mmproj.clone()) {
            if let Some(output) = failure
                .output
                .as_deref()
                .filter(|output| is_projector_failure(output))
            {
                multimodal = MultimodalStatus::EngineUpgradeRequired {
                    projector_type: manifest::gguf_projector_type(&mmproj),
                    engine_build: binary.facts.build.clone(),
                };
                if let Some(cache) = &cache {
                    if let Ok(status) = cache.record(
                        &mmproj,
                        &binary.facts.build,
                        MmprojVerdict::Incompatible,
                        output,
                    ) {
                        multimodal = status;
                    }
                }
                plan.mmproj = None;
                plan.port = free_loopback_port()?;
                compiled = compile_for(&plan, &binary.features)?;
                outcome = self
                    .spawn_llamacpp(
                        LABEL,
                        Launch {
                            binary: &binary.path,
                            args: &compiled.args,
                            key: &key,
                            port: plan.port,
                        },
                        &log,
                        timeout,
                    )
                    .await;
            }
        }
        let origin = match outcome {
            Ok(origin) => origin,
            Err(failure) => {
                return Err(failure.error);
            }
        };
        if let (Some(mmproj), Some(cache)) = (&plan.mmproj, &cache) {
            if multimodal != MultimodalStatus::Ready {
                multimodal = cache
                    .record(mmproj, &binary.facts.build, MmprojVerdict::Compatible, "")
                    .unwrap_or(MultimodalStatus::Ready);
            }
        }
        let keeping = keeper.map(|keeper| {
            let files = SlotFiles {
                client: self.client.clone(),
                origin: origin.clone(),
                key: key.clone(),
            };
            (keeper, files)
        });
        self.published.publish_with_slots(
            LABEL,
            vec![
                (BASE_URL_ENV.to_string(), format!("{origin}/v1")),
                (API_KEY_ENV.to_string(), key),
            ],
            server_slots(&plan, &compiled, &binary.facts.build, keeping),
        );
        Ok(json!({
            "engine": binary.provenance,
            "port": plan.port,
            "plan": plan,
            "fit_plan": fit_plan,
            "explanation": fit_plan.as_ref().map(|fit| &fit.explanation),
            "args": compiled.args,
            "dropped": compiled.dropped,
            "multimodal": multimodal,
            "speculative": speculative_report(&plan, &compiled),
            "log": log.file_path(),
        }))
    }

    async fn wait_llamacpp_ready(
        &self,
        child: &mut tokio::process::Child,
        origin: &str,
        key: &str,
        timeout: Duration,
        log: &EngineLog,
    ) -> Result<(), Box<LaunchFailure>> {
        let deadline = Instant::now() + timeout;
        let url = format!("{origin}/health");
        loop {
            let exited = child
                .try_wait()
                .ok()
                .flatten()
                .map(|status| status.to_string());
            if let Some(status) = exited {
                tokio::time::sleep(READY_POLL).await;
                let output = log.tail().await;
                let excerpt = log.tail_excerpt(ERROR_TAIL_BYTES).await;
                return Err(Box::new(LaunchFailure {
                    error: ServerError::new(
                        500,
                        format!(
                            "llama.cpp 서버가 모델을 로드하는 중 종료되었습니다({status}). {}",
                            excerpt.trim()
                        ),
                    ),
                    output: Some(output),
                }));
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
                return Err(Box::new(LaunchFailure {
                    error: ServerError::new(
                        504,
                        format!(
                            "llama.cpp 서버가 {}초 안에 준비되지 않았습니다.",
                            timeout.as_secs()
                        ),
                    ),
                    output: None,
                }));
            }
            tokio::time::sleep(READY_POLL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_handed_out_only_when_their_number_is_known() {
        let mut plan = LlamaServerPlan::from_environment(
            PathBuf::from("m.gguf"),
            "m",
            None,
            16.0,
            1,
            &|_: &str| None,
        );
        let mut compiled = CompiledArgs {
            args: Vec::new(),
            dropped: Vec::new(),
        };
        assert_eq!(server_slots(&plan, &compiled, "b1", None), None);
        plan.parallel = Some(2);
        let slots = server_slots(&plan, &compiled, "b1", None);
        let published = PublishedEndpoints::default();
        let url = "http://127.0.0.1:9/v1";
        let values = vec![(BASE_URL_ENV.to_string(), url.to_string())];
        published.publish_with_slots(LABEL, values.clone(), slots.clone());
        assert!(slots.is_some() && published.slots(url) == slots);
        assert_eq!(published.slots("http://127.0.0.1:8/v1"), None);
        published.publish(LABEL, values);
        assert_eq!(published.slots(url), None);
        compiled.dropped.push(llama_server::args::DroppedOption {
            option: "parallel".into(),
            reason: "not supported by this build".into(),
        });
        assert_eq!(server_slots(&plan, &compiled, "b1", None), None);
    }
}
