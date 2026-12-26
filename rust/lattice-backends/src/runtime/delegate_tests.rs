use std::sync::{Arc, Mutex};

use axum::routing::post;
use lattice_harness::model_gateway::InferenceGateway;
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
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");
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
    let coverage = runtime.gateway_coverage();
    assert_eq!(
        (coverage.gateway, coverage.direct),
        (count as u64, count as u64)
    );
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
    let governor = Arc::new(lattice_base::resource::CpuGovernor::for_host());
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

type MlxSeen = Arc<Mutex<Vec<(Value, Option<(u32, u32)>)>>>;

fn observe(record: &MlxSeen, body: &Value) {
    let dims = body["image_path"]
        .as_str()
        .and_then(|path| ::image::open(path).ok())
        .map(|image| (image.width(), image.height()));
    record.lock().unwrap().push((body.clone(), dims));
}

async fn mlx_recording_server() -> (String, MlxSeen) {
    let seen: MlxSeen = Arc::default();
    let on_generate = Arc::clone(&seen);
    let on_stream = Arc::clone(&seen);
    let app = axum::Router::new()
        .route(
            "/mlx/generate",
            post(move |axum::Json(body): axum::Json<Value>| {
                let record = Arc::clone(&on_generate);
                async move {
                    observe(&record, &body);
                    axum::Json(json!({"text": "A red square."}))
                }
            }),
        )
        .route(
            "/mlx/stream",
            post(move |axum::Json(body): axum::Json<Value>| {
                let record = Arc::clone(&on_stream);
                async move {
                    observe(&record, &body);
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        "data: {\"text\":\"A red \"}\n\ndata: {\"text\":\"square.\"}\n\ndata: [DONE]\n\n",
                    )
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), seen)
}

fn mlx_runtime(home: &std::path::Path, origin: String) -> Arc<ModelRuntime> {
    let env: SharedEnv = Arc::new(|_: &str| None);
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");
    let mlx = MlxClient::new(
        client.clone(),
        Arc::new(move || Some(origin.clone())),
        "token",
    );
    let runtime = Arc::new(ModelRuntime::new(
        RuntimeConfig {
            home: home.to_path_buf(),
            scratch_dir: home.join("scratch"),
            env: Arc::clone(&env),
            host: HostFacts {
                os: "macos",
                arch: "aarch64",
                ram_gb: 32.0,
                available_ram_gb: None,
            },
            mlx_ready: Arc::new(|| true),
            user_keys: None,
        },
        client,
        mlx,
    ));
    runtime.registry().insert(
        "mlx:vision::global",
        LoadedModel::Mlx {
            model_id: "vision".into(),
            loader_kind: "mlx_vlm".into(),
        },
    );
    runtime
}

fn png_data_url(width: u32, height: u32) -> String {
    use base64::Engine as _;
    let picture = ::image::DynamicImage::ImageRgb8(::image::RgbImage::new(width, height));
    let mut bytes = Vec::new();
    picture
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            ::image::ImageFormat::Png,
        )
        .unwrap();
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn image_requests() -> Vec<Generation> {
    let mut vision = Generation::chat("What is in the picture?");
    vision.image_data = Some(png_data_url(3, 2));
    let mut follow_up = vision.clone();
    follow_up.context = Some("[1] colour guide".into());
    follow_up.context_in_turn = true;
    follow_up.messages = vec![
        remote::WireMessage {
            role: "user".into(),
            content: "Describe it.".into(),
        },
        remote::WireMessage {
            role: "assistant".into(),
            content: "It is small.".into(),
        },
    ];
    let mut document = vision.clone();
    document.document = true;
    document.cite_sources = false;
    vec![vision, follow_up, document]
}

async fn run_image_requests(runtime: &ModelRuntime) -> Vec<String> {
    let mut outputs = Vec::new();
    for request in image_requests() {
        outputs.push(runtime.generate(&request).await.unwrap());
        let mut streamed = String::new();
        runtime
            .stream(&request, |chunk| {
                streamed.push_str(&chunk);
                true
            })
            .await
            .unwrap();
        outputs.push(streamed);
    }
    outputs
}

fn without_image_path(seen: &[(Value, Option<(u32, u32)>)]) -> Vec<(Value, Option<(u32, u32)>)> {
    seen.iter()
        .map(|(body, dims)| {
            let mut body = body.clone();
            let attached = body["image_path"].is_string();
            body["image_path"] = json!(attached);
            (body, *dims)
        })
        .collect()
}

#[tokio::test]
async fn image_bearing_mlx_requests_route_through_the_gateway_with_the_same_bytes() {
    let (origin, seen) = mlx_recording_server().await;
    let home = tempfile::tempdir().unwrap();
    let runtime = mlx_runtime(home.path(), origin);
    let direct = run_image_requests(&runtime).await;
    install(&runtime);
    let routed = run_image_requests(&runtime).await;
    assert_eq!(direct, routed);
    let calls = image_requests().len() * 2;
    let recorded = seen.lock().unwrap().clone();
    assert_eq!(recorded.len(), calls * 2);
    let normalized = without_image_path(&recorded);
    assert_eq!(normalized[..calls], normalized[calls..]);
    let dims: Vec<Option<(u32, u32)>> = recorded.iter().map(|(_, dims)| *dims).collect();
    let expected = [
        Some((3, 2)),
        Some((3, 2)),
        Some((3, 2)),
        Some((3, 2)),
        None,
        None,
    ];
    assert_eq!(dims[..calls], expected);
    assert_eq!(dims[calls..], expected);
    assert!(recorded
        .iter()
        .all(|(body, _)| !body["message"].as_str().unwrap().contains("[image")));
    let scratch = home.path().join("scratch");
    let leftovers = std::fs::read_dir(&scratch)
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(leftovers, 0);
    let events = runtime.inference_events();
    assert_eq!(events.len(), calls);
    assert!(events.iter().all(|event| event.engine == "mlx"));
    let coverage = runtime.gateway_coverage();
    assert_eq!(
        (coverage.gateway, coverage.direct),
        (calls as u64, calls as u64)
    );
    let mut unloaded = Generation::chat("anyone?");
    unloaded.model_id = Some("ghost".into());
    assert!(runtime.generate(&unloaded).await.is_err());
    assert_eq!(runtime.gateway_coverage(), coverage);
}

#[derive(Default)]
struct ScopeCapture {
    seen: Mutex<Vec<(String, String, String)>>,
}

impl lattice_harness_api::exec::InferencePort for ScopeCapture {
    fn infer<'a>(
        &'a self,
        ctx: &'a lattice_harness_api::exec::ExecContext,
        _request: lattice_harness_api::exec::InferenceRequest,
        _sink: Option<Arc<dyn lattice_harness_api::model::TokenSink>>,
    ) -> lattice_harness_api::BoxFuture<
        'a,
        lattice_harness_api::HarnessResult<lattice_harness_api::model::GenerationResponse>,
    > {
        Box::pin(async move {
            ctx.check()?;
            self.seen.lock().unwrap().push((
                ctx.principal().subject.clone(),
                ctx.workspace().workspace_id.clone(),
                ctx.ids().run_id.as_str().to_string(),
            ));
            Ok(lattice_harness_api::model::GenerationResponse {
                model: lattice_harness_api::ids::ModelId::new("golden"),
                text: "scoped".into(),
                tool_calls: Vec::new(),
                stop_reason: lattice_harness_api::model::StopReason::EndTurn,
                usage: lattice_harness_api::model::TokenUsage::default(),
                latency_ms: 0,
            })
        })
    }
}

#[tokio::test]
async fn a_scoped_generation_reaches_the_gateway_as_the_verified_caller() {
    use lattice_harness_api::exec::{Principal, Priority, RunScope, WorkspaceScope};
    let home = tempfile::tempdir().unwrap();
    let runtime = runtime(home.path(), "http://127.0.0.1:9/v1");
    let capture = Arc::new(ScopeCapture::default());
    assert!(runtime.install_inference(capture.clone()));
    let run = RunScope::new(
        "agent-run-42",
        "agent.run",
        Principal {
            subject: "alice@example.com".into(),
            role: "user".into(),
            local_user: false,
        },
        WorkspaceScope {
            workspace_id: "team-a".into(),
            root: None,
        },
    )
    .bind(None, Priority::Agent);
    let request = Generation::chat("Execute the next step.");
    let scoped = runtime.generate_within(&request, Some(&run)).await.unwrap();
    let local = runtime.generate(&request).await.unwrap();
    assert_eq!(scoped, local);
    let seen = capture.seen.lock().unwrap().clone();
    assert_eq!(
        seen[0],
        (
            "alice@example.com".to_string(),
            "team-a".to_string(),
            "agent-run-42".to_string()
        )
    );
    assert_eq!(seen[1].0, "local-user");
    assert_eq!(seen[1].1, "personal");
    run.cancel();
    assert!(runtime.generate_within(&request, Some(&run)).await.is_err());
}

#[tokio::test]
async fn a_server_slot_goes_on_only_for_the_person_who_filled_it() {
    use lattice_base::resource::kv::{EngineIdentity, ServerSlots, SlotState};
    use lattice_base::runtime::epoch::retire_workspace;

    let (base, seen) = recording_server(false).await;
    let home = tempfile::tempdir().unwrap();
    let runtime = runtime(home.path(), &base);
    install(&runtime);
    let slots = ServerSlots::new(EngineIdentity::new("golden", "t", "c", "f16"), 2);
    let publish = |slots: Option<ServerSlots>| {
        runtime.servers().published().publish_with_slots(
            "llamacpp",
            vec![("LLAMACPP_BASE_URL".into(), base.clone())],
            slots,
        );
    };
    publish(Some(slots.clone()));
    let ask = |workspace: &str, person: &str| {
        let mut request = Generation::chat("hello");
        request.asker = Some(Asker {
            workspace: workspace.into(),
            person: person.into(),
        });
        request
    };
    let ann = ask("slots-a", "ann");
    for request in [&ann, &ann, &ask("slots-a", "bob"), &ann] {
        runtime.generate(request).await.unwrap();
    }
    retire_workspace("slots-a");
    runtime.generate(&ann).await.unwrap();
    let nobody = Generation::chat("hello");
    runtime.generate(&nobody).await.unwrap();
    runtime.generate(&nobody).await.unwrap();
    let used: Vec<(u64, bool)> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|body| {
            let body: Value = serde_json::from_str(body).unwrap();
            (
                body["id_slot"].as_u64().unwrap(),
                body["cache_prompt"].as_bool().unwrap(),
            )
        })
        .collect();
    let first = used[0].0;
    assert_eq!(used[1], (first, true));
    assert_eq!(used[2], (1 - first, false));
    assert_eq!(used[3], (first, true));
    assert!(used[4..].iter().all(|(_, continues)| !continues));
    assert_eq!(slots.count(SlotState::InFlight), 0);
    publish(None);
    runtime.generate(&ann).await.unwrap();
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert!(!last.contains("id_slot"));
}
