mod common;
#[path = "common/product_controls.rs"]
mod product_controls;

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{client, FixedProvider, TestGateway};
use lattice_auth::governance::policy::DefaultPolicyEngine;
use lattice_harness::mock::{mock_profile, ScriptedBackend, StaticRouter};
use lattice_harness_api::ids::{RunId, ToolCallId};
use lattice_harness_api::model::{ModelBackend, ModelRouter, ModelTier};
use lattice_harness_api::security::{AutonomyMode, PolicyEngine, ProcessRole, SecretStore};
use lattice_harness_api::tool::{ToolInvocation, ToolRegistry};
use lattice_host::gateway::harness::model_setup::{install, HttpModelFetcher, SetupBody};
use lattice_host::gateway::harness::HarnessRuntime;
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::gateway::product::product_router;
use lattice_host::harness_support::registry::{HarnessRegistry, RegistryContext};
use lattice_host::worker_gateway::settings::flag_value;
use lattice_host::GatewayState;
use lattice_ipc::{IpcClient, MemorySecretStore};
use lattice_rag::onnx::fixture::{colour_vision_fixture, embedding_model, word_level_tokenizer};
use lattice_rag::onnx::{models_root, sha256_hex, ModelFetcher};
use product_controls::{product, request};
use serde_json::{json, Value};

const ORIGIN: &str = "http://127.0.0.1:1";
const USER: &str = "harness-owner@lattice.test";

struct Harness {
    gateway: TestGateway,
    product: Arc<OneDoorState>,
    runtime: Option<Arc<HarnessRuntime>>,
    token: String,
    _dir: tempfile::TempDir,
}

fn short_dir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("lh");
    #[cfg(unix)]
    let fixture = builder.tempdir_in("/tmp");
    #[cfg(windows)]
    let fixture = builder.tempdir();
    fixture.expect("tempdir")
}

fn scripted(lines: &[Value]) -> Arc<dyn ModelRouter> {
    let backend = Arc::new(ScriptedBackend::new(mock_profile(
        "scripted",
        ModelTier::Mid,
    )));
    for line in lines {
        match line {
            Value::String(text) => {
                backend.push_text(text);
            }
            calls => {
                let calls: Vec<(&str, Value)> = calls
                    .as_array()
                    .expect("tool calls")
                    .iter()
                    .map(|call| {
                        (
                            call["name"].as_str().expect("name"),
                            call["arguments"].clone(),
                        )
                    })
                    .collect();
                backend.push_tool_calls(calls);
            }
        }
    }
    let lanes: Vec<Arc<dyn ModelBackend>> = vec![backend];
    Arc::new(StaticRouter::new(lanes))
}

async fn start(router: Option<Arc<dyn ModelRouter>>, enabled: bool) -> Harness {
    let dir = short_dir();
    let (state, tokens) = product(dir.path(), &[USER]);
    let product = Arc::new(state);
    let runtime = enabled.then(|| {
        let policy: Arc<dyn PolicyEngine> = Arc::new(DefaultPolicyEngine::new(
            lattice_host::worker_gateway::settings::HarnessSettings::new(
                &product.data_dir,
                &product.agent_root,
            )
            .policy_config(),
        ));
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new(policy));
        let mut runtime = HarnessRuntime::from_product(
            &product,
            ORIGIN,
            lattice_egress::http_client::HttpClientSpec::new(
                lattice_egress::http_client::HttpPurpose::LocalService,
            )
            .build()
            .expect("client"),
        )
        .with_secret_store(secrets);
        if let Some(router) = router {
            runtime = runtime.with_router(router);
        }
        Arc::new(runtime)
    });
    let state = GatewayState::with_client(
        Arc::new(FixedProvider::new(ORIGIN.to_string(), 1)),
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .expect("state")
    .with_agent_root(&product.agent_root)
    .with_product(Arc::clone(&product))
    .with_harness(runtime.clone());
    let gateway = TestGateway::start_with_state(state).await;
    if let Some(runtime) = &runtime {
        for _ in 0..100 {
            if runtime
                .role_states()
                .await
                .iter()
                .all(|state| state.running)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    Harness {
        gateway,
        product,
        runtime,
        token: tokens[0].clone(),
        _dir: dir,
    }
}

impl Harness {
    async fn call(
        &self,
        method: lattice_egress::Method,
        path: &str,
        body: Value,
    ) -> lattice_egress::Response {
        client()
            .request(method, self.gateway.url(path))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .expect("send")
    }

    fn runtime(&self) -> &Arc<HarnessRuntime> {
        self.runtime.as_ref().expect("harness enabled")
    }
}

fn frames(body: &str) -> Vec<(String, Value)> {
    body.split("\n\n")
        .filter_map(|block| {
            let mut event = "message".to_string();
            let mut data = None;
            for line in block.lines() {
                if let Some(name) = line.strip_prefix("event: ") {
                    event = name.trim().to_string();
                } else if let Some(raw) = line.strip_prefix("data: ") {
                    data =
                        Some(serde_json::from_str(raw).unwrap_or(Value::String(raw.to_string())));
                }
            }
            data.map(|data| (event, data))
        })
        .collect()
}

async fn run(harness: &Harness, task: &str) -> (Vec<(String, Value)>, Value) {
    let response = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/run",
            json!({"task": task}),
        )
        .await;
    assert_eq!(response.status(), lattice_egress::StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "text/event-stream"
    );
    let body = tokio::time::timeout(Duration::from_secs(30), response.text())
        .await
        .expect("stream ends")
        .expect("body");
    let frames = frames(&body);
    let outcome = frames
        .iter()
        .find(|(event, _)| event == "outcome")
        .map(|(_, data)| data.clone())
        .unwrap_or_else(|| panic!("no outcome frame in {body}"));
    assert_eq!(
        frames.last().map(|(_, data)| data.clone()),
        Some(json!("[DONE]"))
    );
    (frames, outcome)
}

#[test]
fn the_flag_reads_exactly_one() {
    assert!(flag_value(Some("1")));
    assert!(flag_value(Some(" 1 ")));
    assert!(!flag_value(Some("true")));
    assert!(!flag_value(Some("0")));
    assert!(!flag_value(None));
}

#[tokio::test]
async fn with_the_flag_off_every_harness_route_is_a_404() {
    let harness = start(None, false).await;
    for (method, path) in [
        (lattice_egress::Method::POST, "/harness/run"),
        (lattice_egress::Method::GET, "/harness/status"),
        (lattice_egress::Method::POST, "/harness/kill"),
        (lattice_egress::Method::POST, "/harness/secrets/migrate"),
        (lattice_egress::Method::GET, "/harness/images/status"),
        (lattice_egress::Method::POST, "/harness/images/search"),
    ] {
        let response = harness.call(method, path, json!({"task": "x"})).await;
        assert_eq!(
            response.status(),
            lattice_egress::StatusCode::NOT_FOUND,
            "{path}"
        );
        let body: Value = response.json().await.expect("json");
        assert_eq!(body, json!({"detail": "Not Found"}));
    }
    harness.gateway.stop().await;
}

#[tokio::test]
async fn a_scripted_run_succeeds_and_streams_its_trajectory_with_a_loop_summary() {
    let router = scripted(&[
        json!("The workspace is ready."),
        json!(r#"{"verdict":"pass","reasons":["grounded"],"confidence":0.9}"#),
    ]);
    let harness = start(Some(router), true).await;
    let (frames, outcome) = run(&harness, "Is the workspace ready?").await;
    let trajectory: Vec<&Value> = frames
        .iter()
        .filter(|(event, _)| event == "trajectory")
        .map(|(_, data)| data)
        .collect();
    assert!(trajectory.len() >= 3, "{trajectory:?}");
    assert_eq!(trajectory[0]["event"]["event"], "run_started");
    assert!(trajectory
        .iter()
        .any(|record| record["event"]["event"] == "model_call"));
    assert!(trajectory
        .iter()
        .any(|record| record["event"]["event"] == "verification"));
    assert_eq!(trajectory.last().unwrap()["event"]["event"], "run_finished");
    assert_eq!(outcome["outcome"]["status"], "succeeded");
    assert_eq!(outcome["outcome"]["answer"], "The workspace is ready.");
    assert_eq!(outcome["outcome"]["verification"]["verdict"], "pass");
    assert_eq!(outcome["loop"]["status"], "succeeded");
    assert_eq!(outcome["loop"]["llm_calls"], 1);
    assert_eq!(outcome["loop"]["parse_errors"], 0);
    assert!(outcome["loop"]["tool_outcomes"].is_object());
    let run_id = outcome["outcome"]["run_id"].as_str().unwrap().to_string();
    harness.runtime().stop_roles().await;
    let written = harness.product.data_dir.join("trajectories");
    assert!(written.exists(), "{run_id} trajectory directory");
    harness.gateway.stop().await;
}

#[tokio::test]
async fn a_mutation_tool_call_is_staged_into_the_review_queue() {
    let router = scripted(&[
        json!([{"name": "edit_file", "arguments": {"path": "notes.md", "old_text": "a", "new_text": "b"}}]),
        json!("I proposed the edit for review."),
        json!(r#"{"verdict":"needs_review","reasons":["staged"]}"#),
    ]);
    let harness = start(Some(router), true).await;
    std::fs::write(harness.product.agent_root.join("notes.md"), "a").expect("seed");
    let (_, outcome) = run(&harness, "Change a to b in notes.md").await;
    let report = &outcome["outcome"]["tool_reports"][0];
    assert_eq!(report["invocation"]["tool"], "edit_file");
    assert_eq!(report["status"], "staged");
    let staged = &outcome["outcome"]["staged"][0];
    let proposal = staged["proposal_id"]
        .as_str()
        .expect("proposal id")
        .to_string();
    assert_eq!(outcome["loop"]["tool_outcomes"]["staged"], 1);
    assert_eq!(outcome["loop"]["policy_decisions"]["require_approval"], 1);
    assert_eq!(outcome["outcome"]["status"], "needs_review");
    assert_eq!(
        std::fs::read_to_string(harness.product.agent_root.join("notes.md")).unwrap(),
        "a"
    );
    let router = product_router(&harness.product);
    let (status, _, item) = request(
        &router,
        Method::GET,
        &format!("/automation/reviews/{proposal}"),
        &harness.token,
        None,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert!(item.to_string().contains(&proposal));
    assert!(item.to_string().contains("harness_action"));
    harness.gateway.stop().await;
}

#[tokio::test]
async fn role_servers_answer_over_their_sockets_and_status_reports_them() {
    let harness = start(Some(scripted(&[])), true).await;
    let states = harness.runtime().role_states().await;
    assert_eq!(states.len(), 3);
    assert!(states.iter().all(|state| state.running), "{states:?}");
    let status: Value = harness
        .call(lattice_egress::Method::GET, "/harness/status", json!({}))
        .await
        .json()
        .await
        .expect("status");
    assert_eq!(status["enabled"], true);
    assert_eq!(status["kill_switch"]["engaged"], false);
    assert!(status["tcc"]["accessibility"].is_string());
    let sandbox = &status["sandbox"];
    assert!(sandbox["backend"].is_string(), "{status}");
    assert!(sandbox["isolation"]["filesystem"].is_string(), "{status}");
    assert_eq!(
        sandbox["ready"],
        sandbox["unmet"].as_array().is_some_and(Vec::is_empty)
    );
    if cfg!(target_os = "macos") {
        assert_eq!(sandbox["backend"], "macos-seatbelt");
        assert_eq!(sandbox["ready"], true);
    }
    let roles = status["roles"].as_array().expect("roles");
    assert_eq!(roles.len(), 3);
    assert!(roles.iter().all(|role| role["running"] == true));
    assert!(roles
        .iter()
        .all(|role| role["socket"].as_str().unwrap().ends_with(".sock")));

    let data_dir = harness.product.data_dir.clone();
    let rag = IpcClient::new(
        &data_dir,
        ProcessRole::Orchestrator,
        ProcessRole::RagMemoryWorker,
    );
    let recalled = rag
        .request(
            "memory.recall",
            None,
            Duration::from_secs(5),
            json!({"text": "anything", "tiers": ["episodic"], "top_k": 3, "min_confidence": 0.0, "verified_only": false, "session": null}),
        )
        .await
        .expect("recall");
    assert!(recalled.is_array());
    let computer = IpcClient::new(
        &data_dir,
        ProcessRole::Orchestrator,
        ProcessRole::ComputerUseAgent,
    );
    let tcc = computer
        .request("computer.tcc", None, Duration::from_secs(5), json!({}))
        .await
        .expect("tcc");
    assert!(tcc["screen_recording"].is_string());
    let refused = computer
        .request("sandbox.exec", None, Duration::from_secs(5), json!({}))
        .await;
    assert!(refused.is_err());
    let sandbox = IpcClient::new(
        &data_dir,
        ProcessRole::Orchestrator,
        ProcessRole::CodeSandboxWorker,
    );
    let denied = sandbox
        .request(
            "sandbox.exec",
            None,
            Duration::from_secs(5),
            json!({"program": "/bin/echo", "args": ["hi"], "autonomy": "strict"}),
        )
        .await;
    assert!(
        denied.is_err(),
        "strict execution needs approval: {denied:?}"
    );
    let runtime = Arc::clone(harness.runtime());
    harness.gateway.stop().await;
    assert!(runtime
        .role_states()
        .await
        .iter()
        .all(|state| !state.running));
}

#[tokio::test]
async fn the_kill_switch_blocks_computer_steps_and_new_runs() {
    let harness = start(Some(scripted(&[json!("unused")])), true).await;
    let engaged: Value = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/kill",
            json!({"engage": true, "reason": "test stop"}),
        )
        .await
        .json()
        .await
        .expect("kill");
    assert_eq!(engaged["kill_switch"]["engaged"], true);
    assert_eq!(engaged["kill_switch"]["reason"], "test stop");

    let registry = HarnessRegistry::build(
        harness.runtime(),
        &RegistryContext {
            scope: Default::default(),
            role: None,
            approvals: None,
            autonomy: AutonomyMode::Trusted,
        },
    )
    .expect("registry");
    assert!(registry.names().contains(&"edit_file".to_string()));
    assert!(!registry.names().contains(&"run_command".to_string()));
    let tool = registry.resolve("computer_step").expect("computer_step");
    let blocked = tool
        .invoke(ToolInvocation {
            call_id: ToolCallId::new("c1"),
            tool: "computer_step".into(),
            arguments: json!({"intent": "type", "event": {"kind": "type", "text": "hello"}}),
            run_id: RunId::new("kill-test"),
            node_id: None,
            workspace_root: None,
            deadline_ms: 0,
            attempt: 1,
        })
        .await
        .expect_err("blocked");
    assert!(
        blocked.to_string().contains("kill switch engaged"),
        "{blocked}"
    );

    let refused = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/run",
            json!({"task": "go"}),
        )
        .await;
    assert_eq!(refused.status(), lattice_egress::StatusCode::CONFLICT);

    let reset: Value = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/kill",
            json!({"engage": false}),
        )
        .await
        .json()
        .await
        .expect("reset");
    assert_eq!(reset["kill_switch"]["engaged"], false);
    let invalid = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/kill",
            json!({"engage": "yes"}),
        )
        .await;
    assert_eq!(invalid.status(), lattice_egress::StatusCode::BAD_REQUEST);
    harness.gateway.stop().await;
}

#[tokio::test]
async fn secret_migration_is_explicit_and_admin_only() {
    let harness = start(Some(scripted(&[])), true).await;
    let response = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/secrets/migrate",
            json!({}),
        )
        .await;
    assert_eq!(response.status(), lattice_egress::StatusCode::FORBIDDEN);
    let response = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/run",
            json!({"task": "  "}),
        )
        .await;
    assert_eq!(response.status(), lattice_egress::StatusCode::BAD_REQUEST);
    let response = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/run",
            json!({"task": "x", "autonomy": "bypass"}),
        )
        .await;
    assert_eq!(response.status(), lattice_egress::StatusCode::FORBIDDEN);
    let anonymous = client()
        .get(harness.gateway.url("/harness/status"))
        .send()
        .await
        .expect("send");
    assert_eq!(anonymous.status(), lattice_egress::StatusCode::UNAUTHORIZED);
    harness.gateway.stop().await;
}

async fn serve_files(files: Vec<(&'static str, Vec<u8>)>) -> String {
    let mut app = axum::Router::new();
    for (path, bytes) in files {
        app = app.route(
            path,
            axum::routing::get(move || async move { bytes.clone() }),
        );
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

fn fixture_body(origin: &str, tokenizer: &str, model_sha: String) -> Value {
    json!({
        "name": "tiny-embed",
        "kind": "embedding",
        "dimensions": 4,
        "max_length": 32,
        "pooling": "mean",
        "query_prefix": "query: ",
        "document_prefix": "passage: ",
        "files": [
            {"path": "model.onnx", "url": format!("{origin}/model.onnx"), "sha256": model_sha},
            {"path": "tokenizer.json", "url": format!("{origin}/tokenizer.json"), "sha256": sha256_hex(tokenizer.as_bytes())},
        ],
        "activate": true,
    })
}

#[tokio::test]
async fn native_models_are_reported_honestly_and_installed_only_by_explicit_admin_setup() {
    let harness = start(Some(scripted(&[])), true).await;
    let status: Value = harness
        .call(lattice_egress::Method::GET, "/harness/status", json!({}))
        .await
        .json()
        .await
        .expect("status");
    assert_eq!(status["retrieval_models"]["embedding"]["backend"], "onnx");
    assert_eq!(
        status["retrieval_models"]["embedding"]["state"],
        "not_installed"
    );
    assert_eq!(
        status["retrieval_models"]["rerank"]["state"],
        "not_installed"
    );

    let words = ["query", ":", "passage", "alpha", "beta"];
    let table: Vec<f32> = (0..(words.len() + 2) * 4)
        .map(|i| (i % 5) as f32 - 2.0)
        .collect();
    let model = embedding_model(&table, words.len() + 2, 4);
    let tokenizer = word_level_tokenizer(&words);
    let origin = serve_files(vec![
        ("/model.onnx", model.clone()),
        ("/tokenizer.json", tokenizer.clone().into_bytes()),
    ])
    .await;
    let good = fixture_body(&origin, &tokenizer, sha256_hex(&model));
    let response = harness
        .call(
            lattice_egress::Method::POST,
            "/harness/models/setup",
            good.clone(),
        )
        .await;
    assert_eq!(response.status(), lattice_egress::StatusCode::FORBIDDEN);
    assert!(!models_root(&harness.product.data_dir)
        .join("tiny-embed")
        .exists());

    let runtime = harness.runtime();
    let fetcher = HttpModelFetcher::new().expect("fetcher");
    let bad: SetupBody =
        serde_json::from_value(fixture_body(&origin, &tokenizer, "a".repeat(64))).expect("body");
    let refused = install(runtime, bad, &fetcher).await.expect_err("mismatch");
    assert!(!refused.is_transient());
    assert!(refused.to_string().contains("sha256 mismatch"));
    let body: SetupBody = serde_json::from_value(good).expect("body");
    let installed = install(runtime, body, &fetcher).await.expect("install");
    assert_eq!(installed["activated"], true);
    assert_eq!(installed["retrieval_models"]["embedding"]["state"], "ready");
    assert_eq!(
        installed["retrieval_models"]["embedding"]["model"],
        "tiny-embed"
    );
    assert!(installed["retrieval_models"]["embedding"]["provider"].is_string());
    let loaded = runtime.retrieval_models().current().await;
    let embedder = loaded.embedder.clone().expect("native embedder");
    assert_eq!(embedder.index_model_id(), "onnx:tiny-embed:4");
    let vectors = embedder
        .embed(
            vec!["alpha beta".into()],
            lattice_harness_api::retrieval::EmbedKind::Query,
        )
        .await
        .expect("embed");
    assert_eq!(vectors[0].len(), 4);
    let denied = HttpModelFetcher::new()
        .expect("fetcher")
        .fetch(
            "http://example.com/model.onnx",
            &harness.product.data_dir.join("x"),
        )
        .await
        .expect_err("plain http off loopback");
    assert!(matches!(
        denied,
        lattice_harness_api::HarnessError::PolicyDenied { .. }
    ));
    harness.gateway.stop().await;
}

fn colour_png(colour: [u8; 3]) -> String {
    use base64::Engine;
    let image = image::RgbImage::from_pixel(24, 16, image::Rgb(colour));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode");
    base64::engine::general_purpose::STANDARD.encode(out.into_inner())
}

async fn post_json(
    harness: &Harness,
    path: &str,
    body: Value,
) -> (lattice_egress::StatusCode, Value) {
    let response = harness.call(lattice_egress::Method::POST, path, body).await;
    let status = response.status();
    (status, response.json().await.expect("json"))
}

#[tokio::test]
async fn native_image_search_degrades_without_a_model_and_ranks_with_one() {
    let harness = start(Some(scripted(&[])), true).await;
    let status: Value = harness
        .call(
            lattice_egress::Method::GET,
            "/harness/images/status",
            json!({}),
        )
        .await
        .json()
        .await
        .expect("status");
    assert_eq!(status["available"], false);
    assert_eq!(status["vision"]["state"], "not_installed");
    let (code, body) = post_json(&harness, "/harness/images/search", json!({"query": "red"})).await;
    assert_eq!(code, lattice_egress::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "vision_model_unavailable");
    let (code, _) = post_json(
        &harness,
        "/harness/images/index",
        json!({"images": [{"source": "a.png", "data": colour_png([255, 0, 0])}]}),
    )
    .await;
    assert_eq!(code, lattice_egress::StatusCode::SERVICE_UNAVAILABLE);

    let (image_model, text_model, tokenizer) = colour_vision_fixture();
    let origin = serve_files(vec![
        ("/model.onnx", image_model.clone()),
        ("/text_model.onnx", text_model.clone()),
        ("/tokenizer.json", tokenizer.clone().into_bytes()),
    ])
    .await;
    let spec = json!({
        "name": "tiny-vision",
        "kind": "vision",
        "dimensions": 3,
        "max_length": 16,
        "image": {"size": 8, "resize": "squash", "mean": [0.5, 0.5, 0.5], "std": [0.5, 0.5, 0.5]},
        "files": [
            {"path": "model.onnx", "url": format!("{origin}/model.onnx"), "sha256": sha256_hex(&image_model)},
            {"path": "text_model.onnx", "url": format!("{origin}/text_model.onnx"), "sha256": sha256_hex(&text_model)},
            {"path": "tokenizer.json", "url": format!("{origin}/tokenizer.json"), "sha256": sha256_hex(tokenizer.as_bytes())},
        ],
    });
    let fetcher = HttpModelFetcher::new().expect("fetcher");
    let body: SetupBody = serde_json::from_value(spec).expect("body");
    let installed = install(harness.runtime(), body, &fetcher)
        .await
        .expect("install");
    assert_eq!(installed["retrieval_models"]["vision"]["state"], "ready");

    let images: Vec<Value> = [
        ("sunset.png", [240, 30, 20]),
        ("forest.png", [20, 220, 30]),
        ("ocean.png", [10, 40, 230]),
    ]
    .iter()
    .map(|(source, colour)| json!({"source": source, "data": colour_png(*colour)}))
    .collect();
    let (code, indexed) =
        post_json(&harness, "/harness/images/index", json!({"images": images})).await;
    assert_eq!(code, lattice_egress::StatusCode::OK, "{indexed}");
    assert_eq!(indexed["model_id"], "onnx-vision:tiny-vision:3");
    assert_eq!(indexed["total"], 3);
    assert_eq!(indexed["indexed"][0]["width"], 24);

    let (code, found) = post_json(
        &harness,
        "/harness/images/search",
        json!({"query": "blue", "top_k": 2}),
    )
    .await;
    assert_eq!(code, lattice_egress::StatusCode::OK, "{found}");
    assert_eq!(found["mode"], "text");
    assert_eq!(found["hits"].as_array().map(Vec::len), Some(2));
    assert_eq!(found["hits"][0]["source"], "ocean.png");

    let (code, similar) = post_json(
        &harness,
        "/harness/images/search",
        json!({"image": format!("data:image/png;base64,{}", colour_png([250, 10, 10]))}),
    )
    .await;
    assert_eq!(code, lattice_egress::StatusCode::OK, "{similar}");
    assert_eq!(similar["mode"], "image");
    assert_eq!(similar["hits"][0]["source"], "sunset.png");

    let (code, _) = post_json(&harness, "/harness/images/search", json!({})).await;
    assert_eq!(code, lattice_egress::StatusCode::BAD_REQUEST);
    let (code, bad) = post_json(
        &harness,
        "/harness/images/index",
        json!({"images": [{"source": "x", "data": "bm90IGFuIGltYWdl"}]}),
    )
    .await;
    assert_eq!(code, lattice_egress::StatusCode::BAD_REQUEST, "{bad}");

    let id = found["hits"][0]["id"].clone();
    let (code, removed) = post_json(&harness, "/harness/images/remove", json!({"id": id})).await;
    assert_eq!(code, lattice_egress::StatusCode::OK);
    assert_eq!(removed["removed"], 1);
    let status: Value = harness
        .call(
            lattice_egress::Method::GET,
            "/harness/images/status",
            json!({}),
        )
        .await
        .json()
        .await
        .expect("status");
    assert_eq!(status["available"], true);
    assert_eq!(status["indexed"], 2);
    harness.gateway.stop().await;
}
