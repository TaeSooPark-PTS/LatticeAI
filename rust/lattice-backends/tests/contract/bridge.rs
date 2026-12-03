use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lattice_backends::catalog::{list_all, CatalogSource};
use lattice_backends::download::{ollama_pull, safe_file_name, DownloadRequest, Downloader};
use lattice_backends::mlx_bridge::{MlxBridgeBackend, METHOD_GENERATE, METHOD_UNLOAD};
use lattice_backends::profile_probe::{ProfileProber, PROBE_CACHE_FILE};
use lattice_harness::api::model::{
    BackendKind, Constraint, ModelBackend, ModelLocality, ModelTier, ToolCallingMode,
};
use lattice_harness::api::security::{IpcEnvelope, IpcReply, IpcTransport, ProcessRole};
use lattice_harness::api::{BoxFuture, HarnessError, HarnessResult, API_VERSION};
use lattice_harness::mock::{mock_profile, ScriptedBackend};
use lattice_harness::strategy::{JSON_PREFILL, REACT_STOP};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::openai::{base_request, moded};
use crate::support::{ndjson, profile, Reply, Stub};

type Scripted = (u64, Result<Value, HarnessError>);

#[derive(Default)]
struct FakeTransport {
    envelopes: Mutex<Vec<IpcEnvelope>>,
    replies: Mutex<VecDeque<Scripted>>,
}

impl FakeTransport {
    fn push(&self, offset: u64, result: Result<Value, HarnessError>) {
        self.replies
            .lock()
            .expect("replies")
            .push_back((offset, result));
    }

    fn last(&self) -> IpcEnvelope {
        self.envelopes
            .lock()
            .expect("envelopes")
            .last()
            .cloned()
            .expect("an envelope")
    }

    fn count(&self) -> usize {
        self.envelopes.lock().expect("envelopes").len()
    }
}

impl IpcTransport for FakeTransport {
    fn call<'a>(&'a self, envelope: IpcEnvelope) -> BoxFuture<'a, HarnessResult<IpcReply>> {
        Box::pin(async move {
            let sequence = envelope.sequence;
            self.envelopes.lock().expect("envelopes").push(envelope);
            let (offset, result) = self
                .replies
                .lock()
                .expect("replies")
                .pop_front()
                .unwrap_or((0, Err(HarnessError::ipc("no scripted reply"))));
            Ok(IpcReply {
                sequence: sequence + offset,
                result,
            })
        })
    }
}

fn mlx_text(text: &str) -> Result<Value, HarnessError> {
    Ok(
        json!({"text": text, "stop_reason": "end_turn", "usage": {"input": 12, "output": 3, "cache_read": 8, "cache_write": 0}}),
    )
}

#[tokio::test]
async fn mlx_bridge_speaks_ipc_envelopes_for_all_four_modes() {
    let transport = Arc::new(FakeTransport::default());
    transport.push(0, Ok(json!({"text": "", "tool_calls": [{"name": "read_file", "arguments": "{\"path\": \"m\"}"}], "stop_reason": "tool_use"})));
    transport.push(
        0,
        mlx_text("{\"thoughts\":\"\",\"calls\":[],\"final\":\"ok\"}"),
    );
    transport.push(0, mlx_text("w\"}"));
    transport.push(0, mlx_text("Final Answer: ok"));
    let profile = profile(BackendKind::Mlx, ModelLocality::Local);
    let backend = MlxBridgeBackend::new(profile.clone(), transport.clone());

    let native = backend
        .generate(moded(ToolCallingMode::NativeTools, &profile), None)
        .await
        .expect("native");
    let envelope = transport.last();
    assert_eq!(envelope.version, API_VERSION);
    assert_eq!(envelope.target, ProcessRole::ModelBackend);
    assert_eq!(envelope.sender, ProcessRole::Orchestrator);
    assert_eq!(envelope.method, METHOD_GENERATE);
    assert!(envelope.deadline_ms > 0);
    assert_eq!(envelope.payload["tools"][0]["name"], "read_file");
    assert_eq!(native.tool_calls[0].arguments, json!({"path": "m"}));

    backend
        .generate(moded(ToolCallingMode::ConstrainedDecoding, &profile), None)
        .await
        .expect("constrained");
    assert_eq!(
        transport.last().payload["constraint"]["kind"],
        "json_schema"
    );

    let repaired = backend
        .generate(moded(ToolCallingMode::JsonRepair, &profile), None)
        .await
        .expect("repair");
    let payload = transport.last().payload;
    assert_eq!(payload["prefill"], JSON_PREFILL);
    assert_eq!(
        payload["messages"]
            .as_array()
            .and_then(|m| m.last())
            .expect("last")["role"],
        "assistant"
    );
    assert!(repaired.text.starts_with(JSON_PREFILL));
    assert_eq!(repaired.usage.cache_read, 8);

    backend
        .generate(moded(ToolCallingMode::ReAct, &profile), None)
        .await
        .expect("react");
    let stops = transport.last().payload["sampling"]["stop"].clone();
    assert!(stops
        .as_array()
        .expect("stop")
        .iter()
        .any(|stop| stop == REACT_STOP));
    let sequences: Vec<u64> = transport
        .envelopes
        .lock()
        .expect("e")
        .iter()
        .map(|e| e.sequence)
        .collect();
    assert_eq!(sequences, vec![1, 2, 3, 4]);
}

#[tokio::test]
async fn mlx_bridge_rejects_unsupported_constraints_mismatched_replies_and_relays_errors() {
    let transport = Arc::new(FakeTransport::default());
    let backend = MlxBridgeBackend::new(
        profile(BackendKind::Mlx, ModelLocality::Local),
        transport.clone(),
    );
    let mut gbnf = base_request();
    gbnf.constraint = Constraint::Gbnf {
        grammar: "root ::= \"a\"".to_string(),
    };
    assert!(matches!(
        backend.generate(gbnf, None).await,
        Err(HarnessError::Unsupported { .. })
    ));
    assert_eq!(transport.count(), 0);

    transport.push(7, mlx_text("late"));
    assert!(matches!(
        backend.generate(base_request(), None).await,
        Err(HarnessError::Ipc { .. })
    ));
    transport.push(
        0,
        Err(HarnessError::backend("mlx", "metal out of memory", true)),
    );
    let error = backend
        .generate(base_request(), None)
        .await
        .expect_err("relayed");
    assert!(error.is_transient());
    transport.push(
        0,
        Ok(json!({"text": "", "tool_calls": [{"name": "x", "arguments": "[1"}]})),
    );
    assert!(matches!(
        backend.generate(base_request(), None).await,
        Err(HarnessError::ModelOutput { .. })
    ));
    transport.push(0, Ok(json!({})));
    backend.unload().await.expect("unload");
    assert_eq!(transport.last().method, METHOD_UNLOAD);
}

#[tokio::test]
async fn profile_probe_scores_with_the_agent_kernel_and_caches_per_version() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ideal = r#"{"thoughts": "w", "action": "write_file", "args": {"path": "probe.txt", "content": "hello\nshe said \"hi\""}}"#;
    let repaired = r#"{"thoughts": "w", "action": "write_file", "args": {"path": "probe.txt", "content": "hello",}}"#;
    let backend = ScriptedBackend::new(mock_profile("probe-model", ModelTier::Slm));
    backend
        .push_text(ideal)
        .push_text(repaired)
        .push_text("I cannot do that");
    let prober = ProfileProber::new(dir.path()).with_samples(3);
    let measured = prober.apply(&backend).await.expect("probe");
    assert!(
        (measured.measured_json_reliability - 0.5).abs() < 1e-6,
        "{}",
        measured.measured_json_reliability
    );
    assert_eq!(backend.requests().len(), 3);
    assert!(backend
        .requests()
        .iter()
        .all(|request| request.sampling.temperature == 0.0));
    assert!(dir.path().join(PROBE_CACHE_FILE).exists());
    let again = prober.measure(&backend).await.expect("cached");
    assert_eq!(again.agent_profile, "guided");
    assert_eq!(backend.requests().len(), 3);
    let document: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(PROBE_CACHE_FILE)).expect("read"),
    )
    .expect("json");
    let key = ProfileProber::cache_key("probe-model");
    assert!(key.starts_with(env!("CARGO_PKG_VERSION")));
    assert!(document["records"][key].is_object());
}

#[tokio::test]
async fn concurrent_first_loads_measure_once_and_record_numbered_choice() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ideal = r#"{"thoughts": "w", "action": "write_file", "args": {"path": "probe.txt", "content": "hello\nshe said \"hi\""}}"#;
    let backend = ScriptedBackend::new(mock_profile("choice-model", ModelTier::Slm));
    backend.push_text(ideal).push_text("2");
    let prober = ProfileProber::new(dir.path())
        .with_samples(1)
        .with_choice_samples(1);
    let (left, right) = tokio::join!(prober.measure(&backend), prober.measure(&backend));
    let (left, right) = (left.expect("left"), right.expect("right"));
    assert_eq!(left, right);
    assert_eq!(backend.requests().len(), 2);
    assert_eq!(left.choice_clean, 1);
    assert!(left.measured_at_ms > 0);
}

#[tokio::test]
async fn catalog_lists_sources_and_reports_dead_ones_as_degraded() {
    let stub = Stub::with_handler(|captured| match captured.path.as_str() {
        "/api/tags" => Reply::json(json!({"models": [{"name": "qwen:7b", "size": 42, "details": {"family": "qwen", "quantization_level": "Q4_K_M"}}]})),
        _ => Reply::json(json!({"data": [{"id": "served-model"}]})),
    })
    .await;
    let listing = list_all(&[
        CatalogSource {
            kind: BackendKind::Ollama,
            base_url: stub.base.clone(),
            api_key: None,
        },
        CatalogSource {
            kind: BackendKind::LlamaCpp,
            base_url: stub.base.clone(),
            api_key: None,
        },
        CatalogSource {
            kind: BackendKind::OpenAiCompatible,
            base_url: crate::support::dead_base().await,
            api_key: None,
        },
    ])
    .await;
    assert_eq!(listing.entries.len(), 2);
    assert_eq!(listing.entries[0].wire_model, "qwen:7b");
    assert_eq!(listing.entries[0].quantization.as_deref(), Some("Q4_K_M"));
    assert_eq!(listing.entries[1].backend, BackendKind::LlamaCpp);
    assert_eq!(listing.degraded.len(), 1);
}

fn payload() -> Vec<u8> {
    (0..1000u32).map(|index| (index % 251) as u8).collect()
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[tokio::test]
async fn downloads_verify_sha256_resume_and_respect_the_allowlist() {
    let stub = Stub::with_handler(|captured| {
        let body = payload();
        match captured
            .headers
            .get("range")
            .and_then(|range| range.strip_prefix("bytes="))
        {
            Some(range) => {
                let start: usize = range.trim_end_matches('-').parse().expect("range");
                let mut reply = Reply::raw(206, "application/octet-stream", body[start..].to_vec());
                reply
                    .headers
                    .push(("content-range", format!("bytes {start}-999/1000")));
                reply
            }
            None => Reply::raw(200, "application/octet-stream", body),
        }
    })
    .await;
    let dir = tempfile::tempdir().expect("tempdir");
    let downloader =
        Downloader::new(dir.path(), vec!["127.0.0.1".to_string()]).expect("downloader");
    let request = DownloadRequest {
        url: format!("{}/weights.bin", stub.base),
        file_name: "weights.bin".to_string(),
        sha256: Some(sha(&payload())),
    };
    let seen = Arc::new(AtomicU64::new(0));
    let observer = seen.clone();
    let progress = move |done: u64, _total: Option<u64>| {
        observer.fetch_max(done, Ordering::SeqCst);
    };
    let file = downloader
        .download(&request, Some(&progress))
        .await
        .expect("download");
    assert_eq!(file.bytes, 1000);
    assert_eq!(std::fs::read(&file.path).expect("read"), payload());
    assert_eq!(seen.load(Ordering::SeqCst), 1000);

    std::fs::write(dir.path().join("again.bin.partial"), &payload()[..400]).expect("partial");
    let resumed = downloader
        .download(
            &DownloadRequest {
                file_name: "again.bin".to_string(),
                ..request.clone()
            },
            None,
        )
        .await
        .expect("resume");
    assert_eq!(resumed.resumed_from, 400);
    assert_eq!(resumed.sha256, sha(&payload()));
    assert_eq!(
        stub.last().headers.get("range").map(String::as_str),
        Some("bytes=400-")
    );

    let wrong = DownloadRequest {
        file_name: "bad.bin".to_string(),
        sha256: Some("00".repeat(32)),
        ..request.clone()
    };
    assert!(matches!(
        downloader.download(&wrong, None).await,
        Err(HarnessError::Backend {
            transient: false,
            ..
        })
    ));
    assert!(!dir.path().join("bad.bin").exists());

    let elsewhere =
        Downloader::new(dir.path(), vec!["huggingface.co".to_string()]).expect("downloader");
    assert!(matches!(
        elsewhere.download(&request, None).await,
        Err(HarnessError::PolicyDenied { .. })
    ));
    assert!(safe_file_name("../escape").is_err());
    assert!(safe_file_name(".hidden").is_err());
}

#[tokio::test]
async fn ollama_pull_follows_progress_until_success() {
    let stub = Stub::scripted(vec![
        Reply::raw(
            200,
            "application/x-ndjson",
            ndjson(&[
                json!({"status": "pulling manifest"}),
                json!({"status": "downloading", "completed": 5, "total": 10}),
                json!({"status": "success"}),
            ]),
        ),
        Reply::raw(
            200,
            "application/x-ndjson",
            ndjson(&[json!({"error": "pull model manifest: file does not exist"})]),
        ),
    ])
    .await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observer = seen.clone();
    let progress =
        move |done: u64, total: Option<u64>| observer.lock().expect("seen").push((done, total));
    ollama_pull(&stub.base, "tiny", Some(&progress))
        .await
        .expect("pull");
    assert_eq!(stub.last().body["model"], "tiny");
    assert_eq!(seen.lock().expect("seen").as_slice(), &[(5, Some(10))]);
    assert!(matches!(
        ollama_pull(&stub.base, "missing", None).await,
        Err(HarnessError::Backend {
            transient: false,
            ..
        })
    ));
}
