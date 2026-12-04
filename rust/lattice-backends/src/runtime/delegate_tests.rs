use std::sync::{Arc, Mutex};

use axum::routing::post;
use lattice_harness::gateway::InferenceGateway;
use lattice_harness_api::model::{ModelBackend, ModelRouter};
use serde_json::{json, Value};

use super::delegate::{RuntimeModelBackend, RuntimeRouter};
use super::mlx::MlxClient;
use super::providers::Endpoint;
use super::registry::LoadedModel;
use super::servers::HostFacts;
use super::*;

type Seen = Arc<Mutex<Vec<String>>>;

async fn recording_server(fail: bool) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let record = Arc::clone(&seen);
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |body: String| {
            let record = Arc::clone(&record);
            async move {
                record.lock().unwrap().push(body.clone());
                if fail {
                    return axum::response::IntoResponse::into_response((
                        axum::http::StatusCode::BAD_GATEWAY,
                        axum::Json(json!({"error": {"message": "engine crashed"}})),
                    ));
                }
                let parsed: Value = serde_json::from_str(&body).unwrap();
                let turns = parsed["messages"].as_array().map(Vec::len).unwrap_or(0);
                axum::response::IntoResponse::into_response(axum::Json(json!({
                    "choices": [{"message": {"content": format!("{{\"turns\":{turns}}} Connect AI STOP tail")}}]
                })))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/v1"), seen)
}

fn runtime(home: &std::path::Path, base_url: &str) -> Arc<ModelRuntime> {
    let env: SharedEnv = Arc::new(|_: &str| None);
    let client = reqwest::Client::new();
    let mlx = MlxClient::new(client.clone(), Arc::new(|| None), "token");
    let runtime = Arc::new(ModelRuntime::new(
        RuntimeConfig {
            home: home.to_path_buf(),
            scratch_dir: home.join("scratch"),
            env,
            host: HostFacts {
                os: "macos",
                arch: "aarch64",
                ram_gb: 32.0,
                available_ram_gb: None,
            },
            mlx_ready: Arc::new(|| false),
            user_keys: None,
        },
        client,
        mlx,
    ));
    runtime.registry().insert(
        "llamacpp:golden::global",
        LoadedModel::Remote {
            provider: "llamacpp".into(),
            model: "golden".into(),
            endpoint: Endpoint {
                provider: "llamacpp".into(),
                base_url: base_url.into(),
                api_key: None,
                local_server: true,
            },
        },
    );
    runtime
}

fn install(runtime: &Arc<ModelRuntime>) {
    let backend: Arc<dyn ModelBackend> =
        Arc::new(RuntimeModelBackend::new(Arc::downgrade(runtime)));
    let router: Arc<dyn ModelRouter> = Arc::new(RuntimeRouter::new(backend));
    assert!(runtime.install_inference(Arc::new(InferenceGateway::new(router))));
    assert!(
        !runtime.install_inference(Arc::new(InferenceGateway::new(Arc::new(
            RuntimeRouter::new(Arc::new(RuntimeModelBackend::new(Arc::downgrade(runtime))))
        ))))
    );
}

fn requests() -> Vec<Generation> {
    let mut agent = Generation::chat("Execute the next step.");
    agent.context = Some("Agent rules".into());
    agent.stop = vec!["STOP".into()];
    agent.prefix = Some("{".into());
    agent.max_tokens = 256;
    agent.temperature = 0.15;
    let mut extraction = Generation::chat("Extract the owner.");
    extraction.document = true;
    extraction.cite_sources = false;
    extraction.max_tokens = 64;
    extraction.temperature = 0.0;
    let mut follow_up = Generation::chat("and the index?");
    follow_up.context = Some("[1] index doc".into());
    follow_up.context_in_turn = true;
    follow_up.messages = vec![
        remote::WireMessage {
            role: "user".into(),
            content: "what is the cache?".into(),
        },
        remote::WireMessage {
            role: "assistant".into(),
            content: "It keeps prefixes.".into(),
        },
    ];
    vec![agent, extraction, follow_up]
}

#[tokio::test]
async fn routed_generation_sends_the_same_bytes_and_returns_the_same_text() {
    let (base, seen) = recording_server(false).await;
    let home = tempfile::tempdir().unwrap();
    let runtime = runtime(home.path(), &base);
    let mut direct = Vec::new();
    for request in requests() {
        direct.push(runtime.generate(&request).await.unwrap());
    }
    install(&runtime);
    assert!(runtime.inference_installed());
    let mut routed = Vec::new();
    for request in requests() {
        routed.push(runtime.generate(&request).await.unwrap());
    }
    assert_eq!(direct, routed);
    assert!(routed[0].starts_with('{') && !routed[0].contains("STOP"));
    assert!(routed[1].contains("Lattice AI"));
    let bodies = seen.lock().unwrap().clone();
    let count = requests().len();
    assert_eq!(bodies.len(), count * 2);
    assert_eq!(bodies[..count], bodies[count..]);
    let events = runtime.inference_events();
    assert_eq!(events.len(), count);
    assert!(events.iter().all(|event| event.engine == "llamacpp"));
}

#[tokio::test]
async fn routed_generation_keeps_the_runtime_error_status_and_detail() {
    let (base, _) = recording_server(true).await;
    let home = tempfile::tempdir().unwrap();
    let runtime = runtime(home.path(), &base);
    let request = Generation::chat("hello");
    let direct = runtime.generate(&request).await.unwrap_err();
    install(&runtime);
    let routed = runtime.generate(&request).await.unwrap_err();
    assert_eq!(direct, routed);
    let mut missing = Generation::chat("hello");
    missing.model_id = Some("ghost".into());
    assert_eq!(runtime.generate(&missing).await.unwrap_err().status, 400);
}

async fn sse_recording_server(chunks: Vec<String>) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let record = Arc::clone(&seen);
    let body_text: String = chunks
        .into_iter()
        .map(|chunk| {
            format!(
                "data: {}\n\n",
                json!({"choices": [{"delta": {"content": chunk}}]})
            )
        })
        .chain(std::iter::once("data: [DONE]\n\n".to_string()))
        .collect();
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |body: String| {
            let record = Arc::clone(&record);
            let payload = body_text.clone();
            async move {
                record.lock().unwrap().push(body);
                (
                    [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                    payload,
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/v1"), seen)
}

#[tokio::test]
async fn routed_stream_sends_the_same_bytes_and_emits_same_normalized_text() {
    let (base, seen) = sse_recording_server(vec![
        "Hello from ".into(),
        "Connect".into(),
        " AI workspace.".into(),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    let runtime = runtime(home.path(), &base);

    let mut direct_texts = Vec::new();
    for request in requests() {
        let mut out = String::new();
        runtime
            .stream(&request, |chunk| {
                out.push_str(&chunk);
                true
            })
            .await
            .unwrap();
        direct_texts.push(out);
    }

    install(&runtime);
    let mut routed_texts = Vec::new();
    for request in requests() {
        let mut out = String::new();
        runtime
            .stream(&request, |chunk| {
                out.push_str(&chunk);
                true
            })
            .await
            .unwrap();
        routed_texts.push(out);
    }

    assert_eq!(direct_texts, routed_texts);
    assert!(routed_texts[0].contains("Lattice AI"));
    let bodies = seen.lock().unwrap().clone();
    let count = requests().len();
    assert_eq!(bodies.len(), count * 2);
    assert_eq!(bodies[..count], bodies[count..]);
    let events = runtime.inference_events();
    assert_eq!(events.len(), count);
    assert!(events.iter().all(|event| event.engine == "llamacpp"));
}

#[tokio::test]
async fn routed_stream_stops_on_consumer_abort_and_loop_guard() {
    let line = "Repeating stream line for loop guard.\n".to_string();
    let (base, seen) = sse_recording_server(vec![
        line.clone(),
        line.clone(),
        line.clone(),
        line.clone(),
        line.clone(),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    let runtime = runtime(home.path(), &base);
    install(&runtime);

    let mut received = Vec::new();
    runtime
        .stream(&Generation::chat("loop test"), |chunk| {
            received.push(chunk);
            true
        })
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(received.concat(), line.repeat(3));
    let events = runtime.inference_events();
    assert_eq!(events.len(), 1);
    assert!(events[0]
        .decisions
        .contains(&lattice_harness_api::model::DecisionCode::LoopGuardTriggered));

    let mut aborted = Vec::new();
    runtime
        .stream(&Generation::chat("abort test"), |chunk| {
            aborted.push(chunk);
            false
        })
        .await
        .unwrap();
    assert_eq!(aborted.len(), 1);
}

#[tokio::test]
async fn streaming_and_generation_engage_cpu_governor_decode_guard() {
    let (base, _) = sse_recording_server(vec!["chunk1 ".into(), "chunk2".into()]).await;
    let home = tempfile::tempdir().unwrap();
    let runtime = runtime(home.path(), &base);
    let governor = Arc::new(lattice_resource::CpuGovernor::for_host());
    assert!(runtime.install_cpu_governor(Arc::clone(&governor)));
    assert!(!governor.is_decoding_interactive());
    assert!(governor.prefetch_allowed());

    let mut observed_during_stream = false;
    let mut observed_prefetch = true;
    runtime
        .stream(&Generation::chat("throttle test"), |_| {
            observed_during_stream = governor.is_decoding_interactive();
            observed_prefetch = governor.prefetch_allowed();
            true
        })
        .await
        .unwrap();
    assert!(observed_during_stream);
    assert!(!observed_prefetch);
    assert!(!governor.is_decoding_interactive());
    assert!(governor.prefetch_allowed());
}
