use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::ballast::BallastProcess;
use super::client::{ChatClient, SampleOptions};
use super::engine::{binary_version, spawn_llama_server, LlamaServerSpec, SpawnedEngine};
use super::schema::{
    utc_date, Conditions, EngineInfo, MemoryWindow, ModelInfo, PerfReport, RunResult,
    WorkloadResult, WorkloadSummary, SCHEMA,
};
use super::workloads::{prefill_messages, WorkloadKind, CHAT_SYSTEM, CHAT_TURNS};

#[derive(Debug, Clone, PartialEq)]
pub enum EngineChoice {
    Url { base_url: String, kind: String },
    LlamaServer(LlamaServerSpec),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunConfig {
    pub engine: EngineChoice,
    pub model_id: String,
    pub model_file: Option<PathBuf>,
    pub expected_sha256: Option<String>,
    pub draft_sha256: Option<String>,
    pub workloads: Vec<WorkloadKind>,
    pub repetitions: u32,
    pub options: SampleOptions,
    pub ballast_bytes: u64,
    pub out_dir: PathBuf,
    pub api_key: Option<String>,
    pub request_timeout: Duration,
    pub measure_bandwidth: bool,
    pub notes: Vec<String>,
    pub session_nonce: Option<String>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub fn plan_hash(engine: &EngineInfo, model: &ModelInfo) -> String {
    let mut hasher = Sha256::new();
    let mut field = |part: &str| {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    };
    field(&engine.kind);
    if let Some(digest) = &engine.binary_sha256 {
        field(digest);
    }
    field(engine.build.as_deref().unwrap_or(""));
    let mut args = engine.args.iter();
    while let Some(arg) = args.next() {
        if arg == "--port" || arg == "-m" || arg == "--slot-save-path" {
            args.next();
        } else {
            field(arg);
        }
    }
    field(model.digest.as_deref().unwrap_or(&model.id));
    if let Some(draft) = &model.draft_digest {
        field(draft);
    }
    format!(
        "sha256:{}",
        lattice_backends::assets::hex(&hasher.finalize())
    )
}

pub fn report_path(out_dir: &Path, report: &PerfReport) -> PathBuf {
    let slug: String = format!("{}-{}", report.engine.kind, report.model.id)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    out_dir
        .join(utc_date(report.created_at_ms))
        .join(format!("{slug}-{}.json", report.created_at_ms))
}

struct Session<'a> {
    client: &'a ChatClient,
    options: SampleOptions,
    nonce: &'a str,
    rag: &'a [super::quality::Case],
}

async fn run_workload(
    session: &Session<'_>,
    kind: WorkloadKind,
    repetition: u32,
    cold: bool,
    memory: &mut MemoryWindow,
    build: &mut Option<String>,
) -> RunResult {
    let Session {
        client,
        options,
        nonce,
        rag,
    } = *session;
    let system = format!("Session {nonce}-{repetition}. {CHAT_SYSTEM}");
    let mut steps = Vec::new();
    let mut error = None;
    if kind == WorkloadKind::KvRestore {
        let result =
            super::kv::roundtrip(client, &format!("{nonce}-{repetition}"), options.seed).await;
        let (slot, error) = match result {
            Ok(slot) => {
                let error = (!slot.verified())
                    .then(|| "restored slot failed token or cache verification".into());
                (Some(slot), error)
            }
            Err(error) => (None, Some(error)),
        };
        return RunResult {
            slot,
            error,
            steps,
            cold,
            repetition,
        };
    }
    let replay = if let WorkloadKind::Replay { case, stable } = kind {
        match super::replay::requests(
            case,
            stable,
            &format!("Session {nonce}-{repetition}-{}", u8::from(stable)),
        ) {
            Ok(requests) => requests,
            Err(error) => {
                return RunResult {
                    slot: None,
                    repetition,
                    cold,
                    steps,
                    error: Some(error),
                }
            }
        }
    } else if kind == WorkloadKind::CodeEdit {
        super::edit_cases::requests(&system)
    } else {
        Vec::new()
    };
    let needle = match kind {
        WorkloadKind::Needle { tokens } => {
            Some(super::quality::needle(tokens, repetition, options.seed))
        }
        _ => None,
    };
    let quality = match kind {
        WorkloadKind::GroundedAnswers => rag,
        _ => needle.as_slice(),
    };
    let mut messages: Vec<Value> = match kind {
        WorkloadKind::Needle { .. }
        | WorkloadKind::GroundedAnswers
        | WorkloadKind::KvRestore
        | WorkloadKind::Replay { .. }
        | WorkloadKind::CodeEdit => Vec::new(),
        WorkloadKind::MultiTurnChat => vec![json!({"role": "system", "content": system})],
        WorkloadKind::ChatLayout { .. } => Vec::new(),
        WorkloadKind::Prefill { tokens } => {
            let mut messages = prefill_messages(tokens);
            messages[0] = json!({"role": "system", "content": system});
            messages
        }
    };
    let turns: Vec<Option<&str>> = match kind {
        WorkloadKind::MultiTurnChat | WorkloadKind::ChatLayout { .. } => {
            CHAT_TURNS.iter().map(|turn| Some(*turn)).collect()
        }
        WorkloadKind::Needle { .. } | WorkloadKind::GroundedAnswers => vec![None; quality.len()],
        WorkloadKind::KvRestore => Vec::new(),
        WorkloadKind::Prefill { .. } => vec![None, None],
        WorkloadKind::Replay { .. } | WorkloadKind::CodeEdit => vec![None; replay.len()],
    };
    let mut transcript: Vec<(String, String)> = Vec::new();
    for (index, turn) in turns.into_iter().enumerate() {
        if let (WorkloadKind::ChatLayout { turn: layout }, Some(text)) = (kind, turn) {
            messages = super::chat_layout::request(layout, text, index, &transcript);
        } else if let Some(text) = turn {
            messages.push(json!({"role": "user", "content": text}));
        }
        let step = u32::try_from(index).unwrap_or(u32::MAX);
        let started = std::time::Instant::now();
        let request = quality
            .get(index)
            .map(|case| &case.messages)
            .or_else(|| replay.get(index))
            .unwrap_or(&messages);
        match client.chat(step, request, options).await {
            Ok(mut result) => {
                result.sample.quality = quality.get(index).map(|case| case.score(&result));
                if matches!(kind, WorkloadKind::Replay { .. }) {
                    result.sample.action_parsed = Some(
                        lattice_agent_parse::parse::action::extract_action_details(&result.text)
                            .is_ok(),
                    );
                    result.sample.action_latency_ms =
                        Some(started.elapsed().as_secs_f64() * 1000.0);
                }
                if build.is_none() {
                    build.clone_from(&result.engine_build);
                }
                if let (WorkloadKind::ChatLayout { .. }, Some(text)) = (kind, turn) {
                    transcript.push((text.to_string(), result.text.clone()));
                } else if turn.is_some() {
                    messages.push(json!({"role": "assistant", "content": result.text}));
                }
                steps.push(result.sample);
            }
            Err(err) => {
                error = Some(err);
                break;
            }
        }
        memory.observe(&lattice_sys::memory());
    }
    RunResult {
        slot: None,
        repetition,
        cold,
        steps,
        error,
    }
}

pub async fn run(config: &RunConfig) -> Result<(PerfReport, PathBuf), String> {
    let model = model_info(config).await?;
    let created_at_ms = now_ms();
    let mut hardware = lattice_sys::detect_for(model.file.as_deref().map(std::path::Path::new));
    if config.measure_bandwidth {
        let triad = tokio::task::spawn_blocking({
            let threads = hardware.cpu.performance_cores.max(1);
            move || lattice_sys::measure_cpu_triad(64 << 20, Duration::from_millis(500), threads)
        })
        .await
        .map_err(|err| format!("bandwidth probe: {err}"))?;
        hardware.bandwidth.cpu_triad_gbps = Some(triad.gbps);
    }
    let measurement = measure_and_save(config, hardware, model, created_at_ms);
    if config.ballast_bytes == 0 {
        return measurement.await;
    }
    let bytes = config.ballast_bytes;
    let mut ballast = tokio::task::spawn_blocking(move || BallastProcess::spawn(bytes))
        .await
        .map_err(|e| format!("ballast: {e}"))??;
    tokio::select! {
        biased;
        result = ballast.until_exit() => Err(result),
        result = measurement => { ballast.check()?; result }
    }
}

async fn measure_and_save(
    config: &RunConfig,
    hardware: lattice_sys::HardwareProfile,
    model: ModelInfo,
    created_at_ms: u64,
) -> Result<(PerfReport, PathBuf), String> {
    let mut memory = MemoryWindow::default();
    let before = lattice_sys::memory();
    memory.available_before = before.available;
    memory.observe(&before);
    let slot_dir = if config.workloads.contains(&WorkloadKind::KvRestore) {
        if !matches!(config.engine, EngineChoice::LlamaServer(_)) {
            return Err("KV roundtrip requires a dedicated managed engine".into());
        }
        Some(tempfile::tempdir().map_err(|e| e.to_string())?)
    } else {
        None
    };
    let mut api_key = config.api_key.clone();
    let (spawned, mut engine) = match &config.engine {
        EngineChoice::Url { base_url, kind } => (
            None::<SpawnedEngine>,
            EngineInfo {
                kind: kind.clone(),
                base_url: base_url.clone(),
                build: None,
                binary_sha256: None,
                startup_log: None,
                args: Vec::new(),
                spawned: false,
            },
        ),
        EngineChoice::LlamaServer(spec) => {
            let binary_sha256 = if spec.binary.components().count() > 1 {
                let file = spec.binary.clone();
                tokio::task::spawn_blocking(move || {
                    lattice_backends::assets::sha256_file(&file).ok()
                })
                .await
                .map_err(|e| e.to_string())?
            } else {
                None
            };
            let build = binary_version(&spec.binary).await;
            let mut secret = [0u8; 32];
            getrandom::fill(&mut secret).map_err(|e| format!("engine API key: {e}"))?;
            let key = lattice_backends::assets::hex(&secret);
            let spawned =
                spawn_llama_server(spec, &key, slot_dir.as_ref().map(|dir| dir.path())).await?;
            api_key = Some(key);
            let info = EngineInfo {
                kind: "llama-server".to_string(),
                base_url: spawned.base_url.clone(),
                build,
                binary_sha256,
                startup_log: spawned
                    .startup_log
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned),
                args: spawned.args.clone(),
                spawned: true,
            };
            (Some(spawned), info)
        }
    };
    let engine_pid = spawned.as_ref().and_then(SpawnedEngine::pid);
    memory.engine_before = engine_pid.and_then(lattice_sys::process_footprint);
    let outcome = measure(config, &engine, &mut memory, created_at_ms, api_key).await;
    memory.engine_after = engine_pid.and_then(lattice_sys::process_footprint);
    memory.host_after = lattice_sys::process_footprint(std::process::id());
    let after = lattice_sys::memory();
    memory.observe(&after);
    memory.available_after = after.available;
    memory.compressed_after = after.compressed;
    if let Some(spawned) = spawned {
        spawned.stop().await;
    }
    let (workloads, observed_build) = outcome?;
    if engine.build.is_none() {
        engine.build = observed_build;
    }
    let report = PerfReport {
        schema: SCHEMA.to_string(),
        created_at_ms,
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        hardware,
        plan_hash: plan_hash(&engine, &model),
        engine,
        model,
        conditions: Conditions {
            repetitions: config.repetitions,
            temperature: config.options.temperature,
            seed: config.options.seed,
            max_tokens: config.options.max_tokens,
            thinking: config.options.thinking,
            session_nonce: config.session_nonce.clone(),
            prompt_cache: config.options.prompt_cache,
            ballast_bytes: config.ballast_bytes,
            notes: config.notes.clone(),
        },
        memory,
        workloads,
    };
    let path = report_path(&config.out_dir, &report);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("create {}: {err}", parent.display()))?;
    }
    let directory = path.parent().ok_or("missing report directory")?;
    let mut tmp = tempfile::NamedTempFile::new_in(directory).map_err(|err| err.to_string())?;
    serde_json::to_writer_pretty(tmp.as_file_mut(), &report)
        .map_err(|err| format!("encode report: {err}"))?;
    tmp.as_file().sync_all().map_err(|err| err.to_string())?;
    tmp.persist_noclobber(&path)
        .map_err(|err| format!("save {}: {err}", path.display()))?;
    Ok((report, path))
}

async fn measure(
    config: &RunConfig,
    engine: &EngineInfo,
    memory: &mut MemoryWindow,
    created_at_ms: u64,
    api_key: Option<String>,
) -> Result<(Vec<WorkloadResult>, Option<String>), String> {
    let client = ChatClient::new(
        &engine.base_url,
        &config.model_id,
        api_key,
        config.request_timeout,
    )?
    .speaking(super::client::Protocol::for_kind(&engine.kind));
    let nonce = config
        .session_nonce
        .clone()
        .unwrap_or_else(|| format!("{created_at_ms:x}"));
    let rag = if config.workloads.contains(&WorkloadKind::GroundedAnswers) {
        tokio::task::spawn_blocking(super::quality::rag_cases)
            .await
            .map_err(|e| e.to_string())??
    } else {
        Vec::new()
    };
    let session = Session {
        rag: &rag,
        client: &client,
        options: config.options,
        nonce: &nonce,
    };
    let mut build = None;
    let mut first = engine.spawned;
    let mut results = Vec::new();
    for kind in &config.workloads {
        let mut runs = Vec::new();
        for repetition in 0..config.repetitions.max(1) {
            let run = run_workload(&session, *kind, repetition, first, memory, &mut build).await;
            first = false;
            runs.push(run);
        }
        results.push(WorkloadResult {
            name: kind.name(),
            description: kind.description(),
            summary: WorkloadSummary::from_runs(&runs),
            runs,
        });
    }
    Ok((results, build))
}

async fn model_info(config: &RunConfig) -> Result<ModelInfo, String> {
    let file = config.model_file.clone().or_else(|| match &config.engine {
        EngineChoice::LlamaServer(spec) => Some(spec.model.clone()),
        EngineChoice::Url { .. } => None,
    });
    let (digest, bytes) = if let Some(path) = file.as_ref() {
        let path = path.clone();
        let expected = config
            .expected_sha256
            .clone()
            .ok_or("a local model requires --model-sha256")?;
        let bytes =
            tokio::task::spawn_blocking(move || super::artifact::verified_size(&path, &expected))
                .await
                .map_err(|e| e.to_string())??;
        (
            config
                .expected_sha256
                .as_ref()
                .map(|s| format!("sha256:{}", s.to_ascii_lowercase())),
            Some(bytes),
        )
    } else {
        (None, None)
    };
    let draft_digest = match (&config.engine, &config.draft_sha256) {
        (EngineChoice::LlamaServer(spec), Some(expected)) => {
            let path = spec
                .draft
                .clone()
                .ok_or("--draft-sha256 needs --draft-model")?;
            let expected = expected.to_ascii_lowercase();
            let check = expected.clone();
            tokio::task::spawn_blocking(move || super::artifact::verified_size(&path, &check))
                .await
                .map_err(|e| e.to_string())??;
            Some(format!("sha256:{expected}"))
        }
        (EngineChoice::LlamaServer(spec), None) if spec.draft.is_some() => {
            return Err("a draft model requires --draft-sha256".into());
        }
        _ => None,
    };
    Ok(ModelInfo {
        id: config.model_id.clone(),
        file: file.map(|path| path.to_string_lossy().into_owned()),
        digest,
        bytes,
        draft_digest,
    })
}
