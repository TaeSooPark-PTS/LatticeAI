use std::path::Path;
use std::sync::Arc;

use super::*;
use crate::runtime::mlx::MlxClient;
use crate::runtime::servers::HostFacts;
use crate::runtime::RuntimeConfig;

const GIB: u64 = 1024 * 1024 * 1024;

fn push_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u64).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn push_u32(out: &mut Vec<u8>, key: &str, value: u32) {
    push_str(out, key);
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&value.to_le_bytes());
}

fn gguf(arch: &str, blocks: u32, kv_heads: u32, context: u32, tensor_dims: &[u64]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&1u64.to_le_bytes());
    buf.extend_from_slice(&8u64.to_le_bytes());
    push_str(&mut buf, "general.architecture");
    buf.extend_from_slice(&8u32.to_le_bytes());
    push_str(&mut buf, arch);
    push_u32(&mut buf, &format!("{arch}.block_count"), blocks);
    push_u32(&mut buf, &format!("{arch}.context_length"), context);
    push_u32(&mut buf, &format!("{arch}.embedding_length"), 4096);
    push_u32(&mut buf, &format!("{arch}.attention.head_count"), 32);
    push_u32(
        &mut buf,
        &format!("{arch}.attention.head_count_kv"),
        kv_heads,
    );
    push_u32(&mut buf, &format!("{arch}.attention.key_length"), 128);
    push_u32(&mut buf, &format!("{arch}.attention.sliding_window"), 2048);
    push_str(&mut buf, "blk.0.ffn_up.weight");
    buf.extend_from_slice(&(tensor_dims.len() as u32).to_le_bytes());
    for dim in tensor_dims {
        buf.extend_from_slice(&dim.to_le_bytes());
    }
    buf.extend_from_slice(&12u32.to_le_bytes());
    buf.extend_from_slice(&0u64.to_le_bytes());
    buf
}

fn muse_bundle(dir: &Path) {
    std::fs::create_dir_all(dir).expect("dir");
    std::fs::write(
        dir.join("Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"),
        gguf("muse-glimmer", 52, 2, 1_048_576, &[4096, 4096, 1000]),
    )
    .expect("primary");
    std::fs::write(
        dir.join("dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"),
        gguf("dflash", 5, 8, 1_048_576, &[4096, 4096, 30]),
    )
    .expect("drafter");
    std::fs::write(
        dir.join("mmproj-Muse-Glimmer-1.5-30B-INT4.gguf"),
        vec![0u8; 4096],
    )
    .expect("mmproj");
}

fn roomy_hw(dir: &Path) -> lattice_sys::HardwareProfile {
    let mut hw = lattice_sys::detect_for(Some(dir));
    hw.memory.total = 64 * GIB;
    hw.memory.available = Some(48 * GIB);
    hw.memory.gpu_working_set_limit = Some(48 * GIB);
    hw.memory.container_limit = None;
    hw.memory.pressure = Some(lattice_sys::MemoryPressure::Normal);
    hw
}

fn job(dir: &Path, facts: Option<EngineFacts>, body: FitApiRequest) -> FitJob {
    FitJob {
        target: parse_target(&body).expect("target"),
        body,
        dir: dir.to_path_buf(),
        hw: roomy_hw(dir),
        ram_gb: 64.0,
        env: Arc::new(|_: &str| None),
        facts,
        cache: Some(MmprojCompatCache::in_runtime_dir(&dir.join("runtime"))),
    }
}

fn dflash_engine() -> EngineFacts {
    EngineFacts {
        kind: "pinned",
        version: Some("1.1.1".into()),
        build: "12977:1579b0254".into(),
        supports_dflash2: true,
    }
}

fn muse_request() -> FitApiRequest {
    FitApiRequest {
        model_id: "llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF".into(),
        ..FitApiRequest::default()
    }
}

#[test]
fn requests_are_validated_before_any_filesystem_work() {
    let target = parse_target(&muse_request()).expect("target");
    assert_eq!(target.engine, FitEngine::LlamaCpp);
    assert_eq!(target.repo, "meta-models/Muse-Glimmer-1.5-30B-GGUF");
    let mlx = parse_target(&FitApiRequest {
        model_id: "local_mlx:mlx-community/x".into(),
        ..FitApiRequest::default()
    })
    .expect("mlx");
    assert_eq!(mlx.engine, FitEngine::Mlx);
    for bad in [
        FitApiRequest::default(),
        FitApiRequest {
            engine: Some("ollama".into()),
            ..muse_request()
        },
        FitApiRequest {
            pressure_level: Some(9),
            ..muse_request()
        },
        FitApiRequest {
            min_context_tokens: Some(0),
            ..muse_request()
        },
        FitApiRequest {
            model_id: "llamacpp:../../etc".into(),
            ..FitApiRequest::default()
        },
    ] {
        let error = parse_target(&bad).expect_err("invalid");
        assert_eq!(error.status, 400);
        assert_eq!(error.detail["code"], "invalid_request");
    }
}

#[test]
fn muse_fit_pairs_the_drafter_and_reports_the_memory_breakdown() {
    let dir = tempfile::tempdir().expect("dir");
    muse_bundle(dir.path());
    let body = run_fit(job(dir.path(), Some(dflash_engine()), muse_request())).expect("fit");
    assert_eq!(body["plan"]["speculative"]["kind"], "dflash2");
    assert_eq!(body["plan"]["context_tokens"], 32_768);
    assert_eq!(body["speculative"]["choice"]["kind"], "dflash2");
    assert!(body["speculative"]["drafter"]
        .as_str()
        .is_some_and(|path| path.ends_with("dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf")));
    assert_eq!(body["speculative"]["catalog_preferred"], "dflash2");
    assert_eq!(body["selection"]["recommended_default"], false);
    assert_eq!(body["selection"]["context_cap_tokens"], 1_048_576);
    assert!(body["selection"]["mmproj"].is_string());
    assert_eq!(body["multimodal"]["status"], "unverified");
    assert_eq!(body["engine"]["supports_dflash2"], true);
    let memory = &body["memory"];
    for key in [
        "model_budget_bytes",
        "estimated_memory_bytes",
        "weights_bytes",
        "drafter_bytes",
        "mmproj_bytes",
        "kv_bytes",
        "headroom_bytes",
    ] {
        assert!(memory[key].is_u64(), "{key}");
    }
    assert!(memory["drafter_bytes"].as_u64() > Some(0));
    assert_eq!(memory["mmproj_bytes"], 4096);
    assert!(!dir.path().join("runtime").exists());
}

#[test]
fn engines_without_dflash2_and_blocked_projectors_fit_text_only() {
    let dir = tempfile::tempdir().expect("dir");
    muse_bundle(dir.path());
    let mmproj = dir.path().join("mmproj-Muse-Glimmer-1.5-30B-INT4.gguf");
    let cache = MmprojCompatCache::in_runtime_dir(&dir.path().join("runtime"));
    let engine = EngineFacts {
        supports_dflash2: false,
        ..dflash_engine()
    };
    cache
        .record(
            &mmproj,
            &engine.build,
            crate::runtime::servers::llama_mmproj::MmprojVerdict::Incompatible,
            "unknown projector type",
        )
        .expect("record");
    let body = run_fit(job(dir.path(), Some(engine), muse_request())).expect("fit");
    assert_ne!(body["plan"]["speculative"]["kind"], "dflash2");
    assert!(body["speculative"]["drafter"].is_null());
    assert_eq!(body["speculative"]["drafter_available"], true);
    assert_eq!(body["multimodal"]["status"], "engine_upgrade_required");
    assert_eq!(body["memory"]["mmproj_bytes"], 0);
    assert_eq!(body["memory"]["drafter_bytes"], 0);

    let missing = run_fit(job(dir.path(), None, muse_request())).expect("no engine");
    assert_eq!(missing["engine"]["kind"], "none");
}

#[test]
fn an_oversized_model_is_refused_with_an_actionable_422() {
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(
        dir.path().join("giant-F16.gguf"),
        gguf("llama", 80, 8, 32_768, &[16_384, 16_384, 4000]),
    )
    .expect("giant");
    let mut fit = job(
        dir.path(),
        Some(dflash_engine()),
        FitApiRequest {
            model_id: "acme/giant-GGUF".into(),
            ..FitApiRequest::default()
        },
    );
    fit.ram_gb = 8.0;
    let error = run_fit(fit).expect_err("refused");
    assert_eq!(error.status, 422);
    assert_eq!(error.detail["code"], "model_too_large");
    assert_eq!(error.detail["capability"], "model_fit");
}

#[tokio::test]
async fn an_uninstalled_model_is_404_and_nothing_is_downloaded() {
    let home = tempfile::tempdir().expect("home");
    let config = RuntimeConfig {
        home: home.path().to_path_buf(),
        scratch_dir: home.path().join("data").join("scratch"),
        env: Arc::new(|_: &str| None),
        host: HostFacts {
            os: "macos",
            arch: "aarch64",
            ram_gb: 32.0,
            available_ram_gb: None,
        },
        mlx_ready: Arc::new(|| false),
        user_keys: None,
    };
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");
    let mlx = MlxClient::new(client.clone(), Arc::new(|| None), "token");
    let runtime = ModelRuntime::new(config, client, mlx);
    let error = runtime.fit_model(muse_request()).await.expect_err("404");
    assert_eq!(error.status, 404);
    assert_eq!(error.detail["code"], "model_not_installed");
    assert!(!hf::hf_models_root(home.path()).exists());
    let invalid = runtime
        .fit_model(FitApiRequest::default())
        .await
        .expect_err("400");
    assert_eq!(invalid.status, 400);
}
