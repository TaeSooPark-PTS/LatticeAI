use std::collections::BTreeMap;
use std::sync::Arc;

use axum::routing::post;
use serde_json::{json, Value};

use super::load::LoadRequest;
use super::mlx::MlxClient;
use super::remote::WireMessage;
use super::servers::HostFacts;
use super::*;

pub(super) fn runtime_with(
    env: BTreeMap<&'static str, String>,
    home: &std::path::Path,
) -> ModelRuntime {
    let env: SharedEnv = Arc::new(move |key: &str| env.get(key).cloned());
    let config = RuntimeConfig {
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
        user_keys: Some(Arc::new(|owner: &str, provider: &str| {
            (owner == "a@example.com" && provider == "groq").then(|| "user-key".to_string())
        })),
    };
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");
    let mlx = MlxClient::new(client.clone(), Arc::new(|| None), "token");
    ModelRuntime::new(config, client, mlx)
}

async fn fake_openai() -> String {
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(|headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| async move {
            let auth = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string();
            if body.get("stream").is_some() {
                let frames = "data: {\"choices\":[{\"delta\":{\"content\":\"Connect AI \"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"streams\"}}]}\n\ndata: [DONE]\n\n";
                return axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(frames))
                    .unwrap_or_default();
            }
            let system = body["messages"][0]["content"].as_str().unwrap_or_default().to_string();
            axum::response::IntoResponse::into_response(axum::Json(json!({
                "choices": [{"message": {"content": format!("OK from Connect AI|{auth}|{}|{system}", body["model"].as_str().unwrap_or_default())}}]
            })))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}/v1")
}

#[tokio::test]
async fn nothing_loaded_answers_like_the_python_router() {
    let home = tempfile::tempdir().expect("home");
    let runtime = runtime_with(BTreeMap::new(), home.path());
    assert_eq!(
        runtime
            .generate(&Generation::chat("hi"))
            .await
            .expect("reply"),
        "No model."
    );
    let mut document = Generation::chat("hi");
    document.document = true;
    assert_eq!(
        runtime.generate(&document).await.expect("reply"),
        "No model loaded."
    );
    let mut missing = Generation::chat("hi");
    missing.model_id = Some("ghost".into());
    let error = runtime.generate(&missing).await.expect_err("not loaded");
    assert_eq!(error.status, 400);
    assert!(!runtime.llm_ready());
}

#[tokio::test]
async fn cloud_models_load_with_the_owners_key_and_generate_natively() {
    let base = fake_openai().await;
    let home = tempfile::tempdir().expect("home");
    let mut env = BTreeMap::new();
    env.insert("OPENAI_BASE_URL", base.clone());
    env.insert("OPENAI_API_KEY", "env-key".to_string());
    let runtime = runtime_with(env, home.path());
    let loaded = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: "openai:gpt-test".into(),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect("load");
    assert_eq!(loaded["status"], "ok");
    assert_eq!(loaded["current"], "openai:gpt-test::global");
    assert!(!runtime.is_on_this_device("openai:gpt-test::global"));
    assert_eq!(loaded["ready_to_chat"], true);
    assert_eq!(loaded["engine"], "openai");
    assert_eq!(loaded["resolution"]["load_id"], "openai:gpt-test");
    let mut chat = Generation::chat("hello");
    chat.context = Some("ctx".into());
    chat.cite_sources = false;
    chat.stop = vec!["|ctx".into()];
    let reply = runtime.generate(&chat).await.expect("generate");
    assert_eq!(reply, "OK from Lattice AI|Bearer env-key|gpt-test");
    let mut streamed = String::new();
    runtime
        .stream(&Generation::chat("hello"), |piece| {
            streamed.push_str(&piece);
            true
        })
        .await
        .expect("stream");
    assert_eq!(streamed, "Lattice AI streams");
    let unloaded = runtime.unload("openai:gpt-test::global").await;
    assert_eq!(unloaded["unloaded"], "openai:gpt-test::global");
    assert_eq!(runtime.current_model(), None);
}

#[tokio::test]
async fn a_cloud_model_without_any_key_is_refused() {
    let home = tempfile::tempdir().expect("home");
    let runtime = runtime_with(BTreeMap::new(), home.path());
    let error = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: "groq:llama".into(),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect_err("no key");
    assert_eq!(error.message(), "Missing API key env var: GROQ_API_KEY");
}

#[tokio::test]
async fn mlx_loads_refuse_downloads_without_consent() {
    let home = tempfile::tempdir().expect("home");
    let mut env = BTreeMap::new();
    env.insert("PATH", String::new());
    let runtime = runtime_with(env, home.path());
    let error = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: "ollama:gemma4".into(),
                ..LoadRequest::default()
            },
            None,
        )
        .await
        .expect_err("engine missing");
    assert_eq!(error.status, 409);
    assert_eq!(error.detail["capability"], "engine_install");
}

#[test]
fn requests_normalize_through_the_engine_aliases() {
    let home = tempfile::tempdir().expect("home");
    let runtime = runtime_with(BTreeMap::new(), home.path());
    assert_eq!(
        runtime.normalize_request("mlx:org/model", Some("mlx")),
        "org/model"
    );
    assert_eq!(
        runtime.normalize_request("org/model", Some("ollama")),
        "ollama:org/model"
    );
    assert_eq!(runtime.normalize_request("openai:gpt", None), "openai:gpt");
    assert_eq!(runtime.provider_for("org/model", None), "local_mlx");
    assert_eq!(runtime.provider_for("groq:x", None), "groq");
}

#[tokio::test]
async fn the_models_body_keeps_the_worker_contract_shape() {
    let home = tempfile::tempdir().expect("home");
    let mut env = BTreeMap::new();
    env.insert("PATH", String::new());
    env.insert("LMSTUDIO_BASE_URL", "http://127.0.0.1:9/v1".into());
    env.insert("OLLAMA_BASE_URL", "http://127.0.0.1:9/v1".into());
    let runtime = runtime_with(env, home.path());
    let body = runtime.models_body().await;
    for key in [
        "recommended",
        "embedding_model",
        "embedding_recommendation",
        "download_progress",
        "cloud",
        "engines",
        "loaded",
        "current",
        "compat_profiles",
        "vision",
        "registry",
    ] {
        assert!(body.get(key).is_some(), "{key}");
    }
    let engines: Vec<&str> = body["engines"]
        .as_array()
        .expect("engines")
        .iter()
        .filter_map(|engine| engine["id"].as_str())
        .collect();
    assert_eq!(
        engines,
        vec![
            "local_mlx",
            "ollama",
            "omlx",
            "vllm",
            "lmstudio",
            "llamacpp",
            "openai",
            "openrouter",
            "groq",
            "together",
            "xai"
        ]
    );
    let first = &body["recommended"][0];
    assert!(first["engine_options"]
        .as_array()
        .is_some_and(|options| !options.is_empty()));
    assert!(matches!(
        first["load_status"].as_str(),
        Some("runtime_not_installed" | "unavailable" | "download_required")
    ));
    assert_ne!(first["load_status"], "loaded");
    assert_eq!(body["vision"]["engine_available"], false);
    let sysinfo = runtime.sysinfo().await;
    assert_eq!(sysinfo["mlx_available"], false);
    assert_eq!(sysinfo["capabilities"]["llm_extraction_ready"], false);
}

#[cfg(unix)]
#[tokio::test]
async fn unloading_the_last_llamacpp_model_releases_the_server_process() {
    let home = tempfile::tempdir().expect("home");
    let runtime = runtime_with(BTreeMap::new(), home.path());
    let remote = |model: &str| LoadedModel::Remote {
        provider: "llamacpp".into(),
        model: model.into(),
        endpoint: super::providers::Endpoint {
            provider: "llamacpp".into(),
            base_url: "http://127.0.0.1:1".into(),
            api_key: None,
            local_server: true,
        },
    };
    runtime
        .servers()
        .spawn(
            "llamacpp",
            std::path::Path::new("/bin/sleep"),
            &["30".into()],
            &[],
        )
        .await
        .expect("spawn");
    assert!(runtime.servers().running("llamacpp").await.is_some());
    runtime.registry().insert("llamacpp:a::global", remote("a"));
    runtime.registry().insert("llamacpp:b::global", remote("b"));
    let first = runtime.unload("llamacpp:a::global").await;
    assert_eq!(first["process_released"], false);
    assert!(runtime.servers().running("llamacpp").await.is_some());
    let last = runtime.unload("llamacpp:b::global").await;
    assert_eq!(last["process_released"], true);
    assert!(runtime.servers().running("llamacpp").await.is_none());

    runtime
        .servers()
        .spawn(
            "llamacpp",
            std::path::Path::new("/bin/sleep"),
            &["30".into()],
            &[],
        )
        .await
        .expect("spawn");
    let mine = "llamacpp:c::owner@example.test";
    runtime.registry().insert(mine, remote("c"));
    let other = runtime
        .unload_for("llamacpp:c", Some("other@example.test"))
        .await;
    assert_eq!(other["process_released"], false);
    assert!(runtime.registry().contains(mine));
    runtime.retire_server("llamacpp", Some("d"));
    assert!(!runtime.registry().contains(mine));
    runtime.registry().insert("llamacpp:d::global", remote("d"));
    runtime.retire_server("llamacpp", Some("c"));
    assert!(runtime.registry().loaded_ids().is_empty());
    runtime.registry().insert(mine, remote("c"));
    let result = runtime
        .unload_for("llamacpp:c", Some("owner@example.test"))
        .await;
    assert_eq!(result["process_released"], true);
    assert!(!runtime.registry().contains(mine));
    assert!(runtime.registry().current().is_none());
    runtime
        .servers()
        .spawn(
            "llamacpp",
            std::path::Path::new("/bin/sleep"),
            &["30".into()],
            &[],
        )
        .await
        .unwrap();
    runtime.registry().insert("llamacpp:c::global", remote("c"));
    let unscoped = runtime.unload("llamacpp:c").await;
    assert_eq!(unscoped["process_released"], true);
    assert!(runtime.servers().running("llamacpp").await.is_none());
}

#[test]
fn generation_converts_into_inference_request_preserving_history_and_sampling() {
    let mut gen = Generation::chat("Follow-up question");
    gen.model_id = Some("qwen-9b".into());
    gen.context = Some("Context snippet".into());
    gen.messages = vec![
        WireMessage {
            role: "user".into(),
            content: "First Q".into(),
        },
        WireMessage {
            role: "assistant".into(),
            content: "First A".into(),
        },
    ];
    gen.max_tokens = 2048;
    gen.temperature = 0.6;
    gen.stop = vec!["END".into()];
    gen.context_in_turn = true;
    let req = lattice_harness_api::exec::InferenceRequest::from(&gen);
    assert_eq!(req.model.as_ref().map(|m| m.as_str()), Some("qwen-9b"));
    assert_eq!(req.segments.len(), 4);
    assert_eq!(req.segments[1].message.joined_text(), "First Q");
    assert_eq!(req.segments[2].message.joined_text(), "First A");
    assert_eq!(
        req.segments[3].message.joined_text(),
        "Context:\nContext snippet\n\nFollow-up question"
    );
    assert_eq!(req.max_tokens, 2048);
    assert_eq!(req.stop, vec!["END".to_string()]);
}

#[test]
fn turn_layout_keeps_the_system_static_and_puts_retrieval_in_the_latest_turn() {
    let mut first = Generation::chat("what is the cache?");
    first.context = Some("[1] cache doc".into());
    first.context_in_turn = true;
    assert!(first.wire_messages().is_empty());
    let wire = first.request_messages();
    assert_eq!(wire.len(), 2);
    assert_eq!(wire[0].role, "system");
    assert_eq!(
        wire[0].content,
        lattice_base::chat_layout::turn_system(true)
    );
    assert_eq!(wire[1].role, "user");
    assert_eq!(
        wire[1].content,
        "Context:\n[1] cache doc\n\nwhat is the cache?"
    );

    let legacy = Generation {
        context_in_turn: false,
        ..first.clone()
    };
    assert!(legacy.wire_messages().is_empty());
    assert!(legacy.system().contains("[1] cache doc"));
    assert_eq!(legacy.user_turn(), "what is the cache?");

    let document = Generation {
        document: true,
        ..first.clone()
    };
    assert!(document.wire_messages().is_empty());
    assert_eq!(document.user_turn(), "what is the cache?");

    let mut second = Generation::chat("and the index?");
    second.context = Some("[1] index doc".into());
    second.context_in_turn = true;
    second.messages = vec![
        WireMessage {
            role: "user".into(),
            content: "what is the cache?".into(),
        },
        WireMessage {
            role: "assistant".into(),
            content: "It keeps prefixes.".into(),
        },
        WireMessage {
            role: "system".into(),
            content: "ignored".into(),
        },
    ];
    let wire = second.wire_messages();
    let roles: Vec<&str> = wire.iter().map(|message| message.role.as_str()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    assert_eq!(wire[0], first.request_messages()[0]);
    let body = remote::chat_body("m", &ModelRuntime::turn(&second), false);
    assert_eq!(body["messages"].as_array().map(Vec::len), Some(4));
}

#[test]
fn consecutive_chat_turns_extend_the_previous_prompt_without_rewriting_it() {
    use lattice_base::chat_layout::{history_window, HistoryMessage, HistoryRole};

    let mut stored: Vec<HistoryMessage> = Vec::new();
    let mut previous: Option<Vec<WireMessage>> = None;
    let mut rewrites = 0;
    let turns = 30;
    for turn in 0..turns {
        let mut request = Generation::chat(format!("question {turn}"));
        request.context = Some(format!("[1] retrieved for turn {turn}"));
        request.context_in_turn = true;
        request.messages = history_window(&stored)
            .iter()
            .map(|message| WireMessage {
                role: message.role.as_str().into(),
                content: message.content.clone(),
            })
            .collect();
        let wire = request.request_messages();
        if let Some(previous) = previous.as_ref() {
            assert_eq!(previous[0], wire[0], "system prompt changed at turn {turn}");
            let stable = &previous[..previous.len() - 1];
            if !wire.starts_with(stable) {
                rewrites += 1;
            }
        }
        stored.push(HistoryMessage::new(
            HistoryRole::User,
            format!("question {turn}"),
        ));
        stored.push(HistoryMessage::new(
            HistoryRole::Assistant,
            format!("answer {turn}"),
        ));
        previous = Some(wire);
    }
    assert!(
        rewrites * 4 <= turns,
        "history prefix rewritten {rewrites} times"
    );
}

#[test]
fn agent_turns_reach_every_wire_as_explicit_messages_with_the_prefix_last() {
    let mut step = Generation::chat("Observation: {}\n\nExecute the next step.");
    step.context = Some("Executor rules".into());
    step.cite_sources = false;
    step.prefix = Some("{".into());
    let legacy = remote::chat_body(
        "m",
        &ModelRuntime::turn(&step.clone().with_turns(Vec::new())),
        false,
    );
    let staged = step.with_turns(vec![
        WireMessage {
            role: "user".into(),
            content: "User request: write".into(),
        },
        WireMessage {
            role: "assistant".into(),
            content: "{\"action\":\"list_dir\"}".into(),
        },
    ]);
    let body = remote::chat_body("m", &ModelRuntime::turn(&staged), false);
    let roles: Vec<&str> = body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|message| message["role"].as_str())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "user", "assistant"]);
    assert_eq!(body["messages"][0], legacy["messages"][0]);
    assert_eq!(body["messages"][4]["content"], "{");
    assert_eq!(
        body["messages"][3]["content"],
        "Observation: {}\n\nExecute the next step."
    );
    let mlx = ModelRuntime::mlx_prompt("m", &staged, None);
    assert_eq!(mlx.messages, staged.messages);
    let request = lattice_harness_api::exec::InferenceRequest::from(&staged);
    assert_eq!(request.segments.len(), 4);
    assert_eq!(request.prefill, "{");
}

#[tokio::test]
async fn cancelled_mlx_load_never_enters_the_registry_and_unloads_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let home = tempfile::tempdir().unwrap();
    let mut runtime = runtime_with(BTreeMap::new(), home.path());
    runtime.config.mlx_ready = Arc::new(|| true);
    let path = home.path().join("fixture.safetensors");
    std::fs::write(&path, b"fixture").unwrap();
    let key = path.display().to_string();
    let request = LoadRequest {
        model_id: key.clone(),
        ..Default::default()
    };
    let loads = Arc::new(AtomicUsize::new(0));
    let unloads = Arc::new(AtomicUsize::new(0));
    let load_count = loads.clone();
    let unload_count = unloads.clone();
    let board = runtime.board().clone();
    let app = axum::Router::new()
        .route(
            "/mlx/load",
            post(move |axum::Json(req): axum::Json<Value>| {
                let board = board.clone();
                let count = load_count.fetch_add(1, Ordering::SeqCst);
                async move {
                    if count == 0 {
                        board.request_cancel(req["model_id"].as_str().unwrap());
                    }
                    axum::Json(json!({"loader_kind":"mock"}))
                }
            }),
        )
        .route(
            "/mlx/unload",
            post(move || {
                unload_count.fetch_add(1, Ordering::SeqCst);
                async { axum::Json(json!({})) }
            }),
        );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    runtime.mlx = MlxClient::new(
        runtime.client.clone(),
        Arc::new(move || Some(origin.clone())),
        "token",
    );
    let error = runtime.prepare_and_load(&request, None).await.unwrap_err();
    assert_eq!(error.status, 499, "{error}");
    assert!(runtime.registry.current().is_none());
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    assert_eq!(unloads.load(Ordering::SeqCst), 1);
    runtime.prepare_and_load(&request, None).await.unwrap();
    assert_eq!(loads.load(Ordering::SeqCst), 2);
    assert_eq!(runtime.registry.current().as_deref(), Some(key.as_str()));
    let second = home.path().join("second.safetensors");
    std::fs::write(&second, b"fixture").unwrap();
    let next = LoadRequest {
        model_id: second.display().to_string(),
        ..Default::default()
    };
    let cancel = runtime.board().clone();
    let next_key = next.model_id.clone();
    let progress = Arc::new(move |event: Value| {
        if event["stage"] == "load" {
            cancel.request_cancel(&next_key);
        }
    });
    let error = runtime
        .prepare_and_load(&next, Some(progress))
        .await
        .unwrap_err();
    assert_eq!(error.status, 499);
    assert_eq!(runtime.registry.current().as_deref(), Some(key.as_str()));
    assert_eq!(loads.load(Ordering::SeqCst), 2);
    assert_eq!(unloads.load(Ordering::SeqCst), 1);
    server.abort();
}

async fn mock_mlx(home: &std::path::Path) -> (ModelRuntime, tokio::task::JoinHandle<()>) {
    let mut runtime = runtime_with(BTreeMap::new(), home);
    runtime.config.mlx_ready = Arc::new(|| true);
    let app = axum::Router::new()
        .route(
            "/mlx/load",
            post(|| async { axum::Json(json!({"loader_kind":"mock"})) }),
        )
        .route("/mlx/unload", post(|| async { axum::Json(json!({})) }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    runtime.mlx = MlxClient::new(
        runtime.client.clone(),
        Arc::new(move || Some(origin.clone())),
        "token",
    );
    (runtime, server)
}

#[tokio::test]
async fn mlx_reload_with_draft_does_not_cancel_the_base() {
    let home = tempfile::tempdir().unwrap();
    let (runtime, server) = mock_mlx(home.path()).await;
    let base = home.path().join("base.safetensors");
    let draft = home.path().join("draft.safetensors");
    std::fs::write(&base, b"fixture").unwrap();
    std::fs::write(&draft, b"fixture").unwrap();
    let mut request = LoadRequest {
        model_id: base.display().to_string(),
        ..Default::default()
    };
    runtime.prepare_and_load(&request, None).await.unwrap();
    assert!(runtime.is_on_this_device(&request.model_id));
    request.draft_model_id = Some(draft.display().to_string());
    runtime.prepare_and_load(&request, None).await.unwrap();
    assert_eq!(
        runtime.registry.current(),
        Some(format!("{}_{}", base.display(), draft.display()))
    );
    server.abort();
}

#[tokio::test]
async fn mlx_reload_after_a_mirror_was_unloaded() {
    let home = tempfile::tempdir().unwrap();
    let (runtime, server) = mock_mlx(home.path()).await;
    let repo = "ggml-org/Qwen3.8-27B-GGUF";
    let mirror = &hf::public_mirrors(repo)[0];
    let dir = hf::hf_model_dir(home.path(), mirror, runtime.env());
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["config.json", "model.safetensors", "tokenizer.json"] {
        std::fs::write(dir.join(file), b"{}").unwrap();
    }
    if let Some(revision) = hf::resolve_revision(mirror, runtime.env()).revision {
        std::fs::write(dir.join(hf::MANAGED_REVISION_FILE), revision).unwrap();
    }
    assert!(hf::model_ready(
        home.path(),
        mirror,
        "local_mlx",
        runtime.env()
    ));
    let request = LoadRequest {
        model_id: format!("mlx:{repo}"),
        allow_download: true,
        ..Default::default()
    };
    runtime.prepare_and_load(&request, None).await.unwrap();
    assert_eq!(runtime.registry.current().as_ref(), Some(mirror));
    runtime.unload(mirror).await;
    runtime.prepare_and_load(&request, None).await.unwrap();
    assert_eq!(runtime.registry.current().as_ref(), Some(mirror));
    server.abort();
}
