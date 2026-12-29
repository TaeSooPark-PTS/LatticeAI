#[path = "common/ollama.rs"]
mod ollama;
#[path = "common/product_controls.rs"]
mod product_controls;
use lattice_backends::runtime::load::LoadRequest;
use lattice_host::gateway::agent_bind::{bind_agent_run, AgentBindState};

use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use lattice_auth::{AuthConfig, AuthState};
use lattice_backends::runtime::providers::Endpoint;
use lattice_backends::runtime::registry::LoadedModel;
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::worker::WorkerSeamClient;
use lattice_host::gateway::product::product_router;
use lattice_host::worker_gateway::runtime_api::{router, NativeRuntime};
use lattice_retrieval::memory_api::self_model_refiner::collect_candidates;
use serde_json::{json, Value};
use tower::ServiceExt;

const PRIVATE: &str = "ORCHIDSECRETS and Aurora are internal projects.";

async fn listen(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

struct Rig {
    dir: tempfile::TempDir,
    runtime: Arc<NativeRuntime>,
    worker: String,
    requests: Arc<Mutex<Vec<String>>>,
    base_url: String,
    tags: Arc<Mutex<Value>>,
}

impl Rig {
    async fn start(local: bool) -> Self {
        let rig = Self::fixture(json!([])).await;
        rig.select(local);
        rig
    }

    async fn fixture(tags: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let tags = Arc::new(Mutex::new(tags));
        let listing = Arc::clone(&tags);
        let provider = Router::new()
            .route(
                "/v1/models",
                axum::routing::get(|| async {
                    Json(json!({"data":[{"id":"alias"},{"id":"ordinary"}]}))
                }),
            )
            .route(
                "/api/tags",
                axum::routing::get(move || {
                    let tags = listing.lock().unwrap().clone();
                    async move { Json(json!({"models":tags})) }
                }),
            )
            .route(
                "/v1/chat/completions",
                post(move |Json(body): Json<Value>| {
                    let prompt = body.to_string();
                    seen.lock().unwrap().push(prompt.clone());
                    async move {
                        let output = if prompt.contains("Extract relationship triples") {
                            json!([])
                        } else if prompt.contains("profile facts") {
                            json!([{"kind":"habit", "text":"weekly Aurora review"}])
                        } else {
                            json!([{"concept":"Aurora","importance":0.95}])
                        }
                        .to_string();
                        if body["stream"] == true {
                            let delta = json!({"choices":[{"delta":{"content":output}}]});
                            format!("data: {delta}\n\ndata: [DONE]\n\n")
                        } else {
                            json!({"choices":[{"message":{"content":output}}]}).to_string()
                        }
                    }
                }),
            );
        let base_url = format!("{}/v1", listen(provider).await);
        let mut runtime = NativeRuntime::new(
            AuthState::new(AuthConfig {
                data_dir: dir.path().to_path_buf(),
                require_auth: false,
                ..AuthConfig::default()
            }),
            dir.path().to_path_buf(),
            HttpClientSpec::new(HttpPurpose::LocalService)
                .bypass_proxy()
                .build()
                .unwrap(),
            Arc::new(|| None),
            Arc::new(|| false),
        );
        runtime.models = Arc::new(ollama::runtime(dir.path(), &base_url));
        let runtime = Arc::new(runtime);
        let worker = listen(router(Arc::clone(&runtime))).await;
        Self {
            dir,
            runtime,
            worker,
            requests,
            base_url,
            tags,
        }
    }

    async fn load(&self, name: &str) {
        let load = LoadRequest {
            model_id: format!("ollama:{name}"),
            ..Default::default()
        };
        self.runtime
            .models
            .prepare_and_load(&load, None)
            .await
            .unwrap();
        self.requests.lock().unwrap().clear();
    }

    fn agent_app(&self, direct: bool) -> (Router, String) {
        let (state, tokens) = product_controls::product_with_worker(
            self.dir.path(),
            &["owner@fixture.local"],
            &self.worker,
        );
        let state = if direct {
            state.with_native_runtime(Arc::clone(&self.runtime))
        } else {
            state
        };
        let bind = AgentBindState::from_product(&state);
        let app = product_router(&state)
            .layer(axum::middleware::from_fn_with_state(bind, bind_agent_run));
        (app, tokens[0].clone())
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let (app, token) = self.agent_app(true);
        let req = Request::post(path)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.oneshot(req).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    fn select(&self, local: bool) {
        let provider = if local { "llamacpp" } else { "openai" };
        let key = if local {
            "llamacpp:demo"
        } else {
            "openai:demo::global"
        };
        self.runtime.models.registry().insert(
            key,
            LoadedModel::Remote {
                provider: provider.into(),
                model: "demo".into(),
                endpoint: Endpoint {
                    provider: provider.into(),
                    base_url: self.base_url.clone(),
                    api_key: None,
                    local_server: local,
                },
            },
        );
    }

    async fn upload(&self, connected: bool) -> Value {
        let (state, tokens) = product_controls::product_with_worker(
            self.dir.path(),
            &["owner@fixture.local"],
            &self.worker,
        );
        let req = Request::post("/upload/document")
            .header("authorization", format!("Bearer {}", tokens[0]))
            .header("x-filename", "confidential.txt")
            .header("x-lattice-visibility", "private")
            .body(Body::from(PRIVATE))
            .unwrap();
        let app = if connected {
            let files = lattice_ingest::local_files_api::LocalFilesState::new(
                state.auth.clone(),
                Some(state.store.clone()),
                state.config.clone(),
            )
            .with_graph(state.graph.clone())
            .with_seam(state.seam.clone());
            lattice_ingest::local_files_api::router(Arc::new(files))
        } else {
            product_router(&state)
        };
        let reply = app.oneshot(req).await.unwrap();
        let status = reply.status();
        let bytes = to_bytes(reply.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        let db =
            rusqlite::Connection::open(self.dir.path().join("knowledge_graph.sqlite")).unwrap();
        let meta: String = db
            .query_row(
                "SELECT metadata_json FROM nodes WHERE id=?1",
                [body["node_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&meta).unwrap()
    }
}

#[tokio::test]
async fn default_product_upload_without_a_worker_keeps_native_rules() {
    let rig = Rig::start(false).await;
    let meta = rig.upload(false).await;
    assert!(rig.requests.lock().unwrap().is_empty());
    assert_eq!(meta["extracted"]["extractor"], "rules-native");
}

#[tokio::test]
async fn private_upload_falls_back_to_rules_when_the_current_model_is_external() {
    let rig = Rig::start(false).await;
    let meta = rig.upload(true).await;
    assert_eq!(meta["visibility"], "private");
    assert_eq!(rig.requests.lock().unwrap().len(), 0, "{meta}");
    assert_eq!(meta["extracted"]["extractor"], "rules-native");
}

#[tokio::test]
async fn private_upload_can_still_use_the_on_device_model() {
    let rig = Rig::start(true).await;
    let meta = rig.upload(true).await;
    assert_eq!(meta["extracted"]["extractor"], "llm-worker", "{meta}");
    let calls = rig.requests.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls
        .iter()
        .all(|request| request.contains("ORCHIDSECRETS")));
}

#[tokio::test]
async fn cached_readiness_cannot_authorize_a_model_that_moved_off_device() {
    let rig = Rig::start(true).await;
    let seam = WorkerSeamClient::new(&rig.worker).unwrap();
    assert!(seam.capabilities().await.llm_extraction_ready);
    rig.select(false);
    let body = json!({"text":PRIVATE,"kind":"document"});
    let result = seam.post_json("/worker/extract", &body).await;
    assert!(result.is_err(), "{result:?}");
    assert!(rig.requests.lock().unwrap().is_empty());
    let fresh = WorkerSeamClient::new(&rig.worker).unwrap();
    assert!(!fresh.capabilities().await.llm_extraction_ready);
}

#[tokio::test]
async fn optional_profile_refinement_is_local_only() {
    let rig = Rig::start(false).await;
    let seam = WorkerSeamClient::new(&rig.worker).unwrap();
    let (_, used) = collect_candidates(Some(&seam), PRIVATE, "chat", true).await;
    assert!(rig.requests.lock().unwrap().is_empty());
    assert!(!used);
    rig.select(true);
    let (_, used) = collect_candidates(Some(&seam), PRIVATE, "chat", true).await;
    assert!(used);
    assert_eq!(rig.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn pack_completion_cannot_present_an_external_model_as_local() {
    use lattice_host::gateway::packs::{models::PackModels, sign_ins::SignIns, AppServices};
    use lattice_packs::services::{Caller, Services};
    use lattice_plugin_api::types::{CompletionRequest, ErrorCode};
    use lattice_retrieval::search_api::RetrievalApiState;
    let rig = Rig::start(false).await;
    let (state, _) = product_controls::product(rig.dir.path(), &["owner@fixture.local"]);
    let services = Arc::new(AppServices {
        runtime: Some(tokio::runtime::Handle::current()),
        store: state.store.clone(),
        retrieval: Arc::new(RetrievalApiState::new(
            state.auth,
            Some(state.store),
            state.config,
        )),
        models: rig.runtime.models.clone(),
        governance: state.governance,
        blobs: rig.dir.path().join("blobs"),
        sign_ins: Arc::new(SignIns::open(rig.dir.path())),
        streams: Default::default(),
        inference: PackModels::installed(rig.dir.path()),
    });
    let complete = || {
        let services = Arc::clone(&services);
        tokio::task::spawn_blocking(move || {
            let caller = Caller {
                user: "owner@fixture.local".into(),
                workspace: "personal".into(),
            };
            let request = CompletionRequest {
                instructions: "Summarize".into(),
                content: PRIVATE.into(),
                schema: None,
                max_tokens: 128,
            };
            services.complete(&caller, &request)
        })
    };
    let result = complete().await.unwrap();
    assert!(rig.requests.lock().unwrap().is_empty());
    assert_eq!(result.unwrap_err().code, ErrorCode::Unavailable);
    rig.select(true);
    let completion = complete().await.unwrap().unwrap();
    assert_eq!(completion.model, "local");
    assert_eq!(rig.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn stale_refinement_target_is_refused_before_generation() {
    let rig = Rig::start(true).await;
    let seam = WorkerSeamClient::new(&rig.worker).unwrap();
    let local = rig.runtime.models.model_on_this_device().unwrap();
    rig.select(false);
    let result = seam
        .stream_sse(
            "/worker/llm/stream",
            &json!({
                "local_only": true, "model_id": local, "message": PRIVATE
            }),
        )
        .await;
    assert_eq!(result.unwrap_err().status(), Some(503));
    assert!(rig.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ollama_remote_alias_never_receives_private_uploads() {
    let rig = Rig::fixture(json!([{"name":"alias","remote_host":"https://cloud.invalid"}])).await;
    rig.load("alias").await;
    let meta = rig.upload(true).await;
    assert!(rig.requests.lock().unwrap().is_empty());
    assert_eq!(meta["extracted"]["extractor"], "rules-native");
}

#[tokio::test]
async fn ollama_remote_alias_is_blocked_by_local_only_chat() {
    let rig = Rig::fixture(json!([{"name":"alias","remote_model":"gemma4"}])).await;
    rig.load("alias").await;
    let (status, body) = rig
        .post(
            "/chat",
            json!({"message":PRIVATE,"network_mode":"local_only","stream":false}),
        )
        .await;
    assert_eq!(
        (status, rig.requests.lock().unwrap().len()),
        (StatusCode::FORBIDDEN, 0),
        "{body}"
    );
    assert_eq!(body["code"], "external_model_blocked");
}

#[tokio::test]
async fn ollama_cloud_suffixes_and_ambiguous_tags_are_external() {
    let rig = Rig::fixture(json!([
        {"name":"gemma4:cloud"},{"name":"gemma4:12b-cloud"},{"name":"alias-cloud:latest"},
        {"name":"mixed"},{"name":"mixed","remote_model":"remote"},
        {"name":"unreadable","remote_host":false},
        {"name":"ordinary:latest","model":"ordinary:latest"}
    ]))
    .await;
    for name in [
        "gemma4:cloud",
        "gemma4:12b-cloud",
        "alias-cloud:latest",
        "mixed",
        "unreadable",
    ] {
        rig.load(name).await;
        assert_eq!(rig.runtime.models.model_on_this_device(), None, "{name}");
    }
    rig.load("ordinary").await;
    assert!(rig.runtime.models.model_on_this_device().is_some());
    let meta = rig.upload(true).await;
    assert_eq!(meta["extracted"]["extractor"], "llm-worker");
}

fn agent_request() -> Value {
    json!({"message":format!("Read confidential.txt and summarize it. {PRIVATE}"),
        "max_steps":1,"probe_profile":false,"agent_profile":"standard","stream":false})
}

#[tokio::test]
async fn local_only_agent_blocks_the_current_external_model_before_any_call() {
    let rig = Rig::start(false).await;
    std::fs::write(
        rig.dir.path().join("network_boundary.json"),
        r#"{"default":"cloud_allowed","users":{"owner@fixture.local":"local_only"}}"#,
    )
    .unwrap();
    let (status, body) = rig.post("/agent", agent_request()).await;
    assert_eq!(
        (status, rig.requests.lock().unwrap().len()),
        (StatusCode::FORBIDDEN, 0),
        "{body}"
    );
    assert_eq!(body["code"], "external_model_blocked");
}

#[tokio::test]
async fn local_only_agent_checks_each_explicit_model_even_with_a_local_default() {
    let rig = Rig::start(false).await;
    rig.select(true);
    for field in ["planning_model", "executing_model", "reviewing_model"] {
        let mut request = agent_request();
        request[field] = json!("openai:demo");
        let (status, body) = rig.post("/agent", request).await;
        assert_eq!(
            (status, rig.requests.lock().unwrap().len()),
            (StatusCode::FORBIDDEN, 0),
            "{field}: {body}"
        );
        assert_eq!(body["code"], "external_model_blocked");
    }
}

#[tokio::test]
async fn direct_ollama_chat_needs_positive_local_tags_for_the_selected_model() {
    use lattice_chat::{ChatConfig, ChatState, ChatWorker, LocalEndpoint};
    let rig =
        Rig::fixture(json!([{"name":"alias","remote_model":"other"},{"name":"ordinary"}])).await;
    let (state, tokens) = product_controls::product(rig.dir.path(), &["owner@fixture.local"]);
    let base = rig.base_url.clone();
    let worker = ChatWorker::new(&rig.worker)
        .unwrap()
        .with_local_endpoint(Arc::new(move || {
            Some(LocalEndpoint {
                provider: "ollama".into(),
                base_url: base.clone(),
                api_key: String::new(),
                model: Some("missing".into()),
                slots: None,
            })
        }));
    let app = lattice_chat::router(
        ChatState::new(
            state.auth,
            ChatConfig::from_data_dir(rig.dir.path(), &state.agent_root),
        )
        .with_worker(worker),
    );
    for model in ["alias", "missing", "ordinary"] {
        let (status, _, body) = product_controls::request(
            &app,
            axum::http::Method::POST,
            "/chat",
            &tokens[0],
            None,
            json!({"model":model,"message":PRIVATE,"network_mode":"local_only","stream":false}),
        )
        .await;
        if model == "ordinary" {
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(!rig.requests.lock().unwrap().is_empty());
        } else {
            assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
            assert!(rig.requests.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn agent_completion_rechecks_policy_after_model_switch() {
    use lattice_agent::seam::worker::Completion;
    let rig = Rig::start(true).await;
    let (state, _) = product_controls::product(rig.dir.path(), &["owner@fixture.local"]);
    let state = state.with_native_runtime(Arc::clone(&rig.runtime));
    let transport = state.loop_config.completion.as_ref().unwrap();
    let turn = Completion {
        message: PRIVATE,
        context: "",
        model_id: None,
        history: &[],
        max_tokens: 32,
        temperature: 0.0,
        stop: &[],
        prefix: "",
    };
    rig.select(false);
    let result = transport.constrained(None, turn, "root ::= \"done\"").await;
    assert!(result.is_err(), "{result:?}");
    assert!(rig.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn agent_worker_cannot_fall_back_to_an_external_model_under_local_only() {
    let rig = Rig::start(false).await;
    let seam = WorkerSeamClient::new(&rig.worker).unwrap();
    let result = seam
        .post_json("/agent/llm", &json!({"message":PRIVATE}))
        .await;
    assert_eq!(result.unwrap_err().status(), Some(403));
    assert!(rig.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn agent_request_can_tighten_but_cannot_relax_the_network_boundary() {
    let rig = Rig::start(false).await;
    let file = rig.dir.path().join("network_boundary.json");
    for (saved, asked) in [
        ("cloud_allowed", "local_only"),
        ("local_only", "cloud_allowed"),
    ] {
        std::fs::write(
            &file,
            json!({"default":"cloud_allowed","workspaces":{"personal":saved}}).to_string(),
        )
        .unwrap();
        let mut request = agent_request();
        request["network_mode"] = json!(asked);
        request["stream"] = json!(true);
        let (status, body) = rig.post("/agent", request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(rig.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn agent_keeps_local_and_permitted_cloud_calls_available() {
    let rig = Rig::start(true).await;
    let file = rig.dir.path().join("network_boundary.json");
    std::fs::write(&file, r#"{"default":"local_only"}"#).unwrap();
    let (status, _) = rig.post("/agent", agent_request()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!rig.requests.lock().unwrap().is_empty());
    rig.requests.lock().unwrap().clear();
    rig.select(false);
    std::fs::write(
        &file,
        r#"{"default":"local_only","users":{"owner@fixture.local":"cloud_allowed"}}"#,
    )
    .unwrap();
    let (status, _) = rig.post("/agent", agent_request()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!rig.requests.lock().unwrap().is_empty());
}

async fn paused_local_run(rig: &Rig, app: &Router, token: &str) -> Value {
    let mut request = agent_request();
    request["network_mode"] = json!("local_only");
    request["human_in_loop"] = json!(true);
    let (status, _, paused) = product_controls::request(
        app,
        axum::http::Method::POST,
        "/agent",
        token,
        None,
        request,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{paused}");
    let approval = json!({
        "run_id": paused["run_id"].as_str().unwrap(),
        "approval_token": paused["approval"]["token"].as_str().unwrap(),
        "approved": true
    });
    rig.requests.lock().unwrap().clear();
    approval
}

async fn resume_agent(app: &Router, token: &str, body: Value) -> (StatusCode, Value) {
    let (status, _, result) = product_controls::request(
        app,
        axum::http::Method::POST,
        "/agent/resume",
        token,
        None,
        body,
    )
    .await;
    (status, result)
}

async fn assert_single_resume(direct: bool) {
    let rig = Rig::start(true).await;
    let (app, token) = rig.agent_app(direct);
    let single = paused_local_run(&rig, &app, &token).await;
    assert_eq!(resume_agent(&app, &token, single).await.0, StatusCode::OK);
    let single_calls = rig.requests.lock().unwrap().len();
    assert_eq!(single_calls, 3);

    let approval = paused_local_run(&rig, &app, &token).await;
    let start = Arc::new(std::sync::Barrier::new(2));
    let resume = || {
        let (app, token, approval, start) = (
            app.clone(),
            token.clone(),
            approval.clone(),
            Arc::clone(&start),
        );
        tokio::task::spawn_blocking(move || {
            let runtime = tokio::runtime::Handle::current();
            start.wait();
            runtime.block_on(resume_agent(&app, &token, approval)).0
        })
    };
    let (first, second) = tokio::join!(resume(), resume());
    let mut statuses = [first.unwrap(), second.unwrap()];
    statuses.sort();
    let calls = rig.requests.lock().unwrap().len();
    assert_eq!(
        (statuses, calls),
        ([StatusCode::OK, StatusCode::NOT_FOUND], single_calls)
    );
    assert_eq!(
        resume_agent(&app, &token, approval).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(rig.requests.lock().unwrap().len(), single_calls);
}

#[tokio::test]
async fn concurrent_resumes_execute_once_with_direct_inference() {
    assert_single_resume(true).await;
}

#[tokio::test]
async fn concurrent_resumes_execute_once_with_a_separate_worker() {
    assert_single_resume(false).await;
}

#[tokio::test]
async fn concurrent_cancellation_wins_while_resume_checks_the_worker() {
    let rig = Rig::start(true).await;
    let (app, token) = rig.agent_app(false);
    let approval = paused_local_run(&rig, &app, &token).await;
    let mut cancel = approval.clone();
    cancel["approved"] = json!(false);
    let (resumed, cancelled) = tokio::join!(
        biased;
        resume_agent(&app, &token, approval),
        resume_agent(&app, &token, cancel)
    );
    assert_eq!(cancelled.0, StatusCode::OK, "{cancelled:?}");
    assert_eq!(cancelled.1["status"], "cancelled");
    assert_eq!(
        (resumed.0, rig.requests.lock().unwrap().len()),
        (StatusCode::NOT_FOUND, 0)
    );
}

async fn assert_resume_blocks_external_override(field: &str) {
    let rig = Rig::start(false).await;
    rig.select(true);
    let mut request = agent_request();
    request["network_mode"] = json!("local_only");
    request["human_in_loop"] = json!(true);
    request["executing_model"] = json!("llamacpp:demo");
    request["reviewing_model"] = json!("llamacpp:demo");
    let (status, paused) = rig.post("/agent", request).await;
    assert_eq!(status, StatusCode::OK, "{paused}");
    let approve = json!({
        "run_id": paused["run_id"].as_str().unwrap(),
        "approval_token": paused["approval"]["token"].as_str().unwrap(),
        "approved": true
    });
    let mut changed = approve.clone();
    changed[field] = json!("openai:demo");
    rig.requests.lock().unwrap().clear();
    let (blocked, body) = rig.post("/agent/resume", changed).await;
    let calls = rig.requests.lock().unwrap().len();
    let (retry, resumed) = rig.post("/agent/resume", approve).await;
    assert_eq!(
        (blocked, calls, retry),
        (StatusCode::FORBIDDEN, 0, StatusCode::OK),
        "{field}: {body}, retry: {resumed}"
    );
    assert_eq!(body["code"], "external_model_blocked");
    assert!(!rig.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn resume_preserves_approval_when_the_execution_override_is_external() {
    assert_resume_blocks_external_override("executing_model").await;
}

#[tokio::test]
async fn resume_preserves_approval_when_the_review_override_is_external() {
    assert_resume_blocks_external_override("reviewing_model").await;
}

#[tokio::test]
async fn resume_accepts_local_overrides_after_the_policy_tightens() {
    let rig = Rig::start(false).await;
    rig.select(true);
    let policy = rig.dir.path().join("network_boundary.json");
    std::fs::write(&policy, r#"{"default":"cloud_allowed"}"#).unwrap();
    let mut request = agent_request();
    request["human_in_loop"] = json!(true);
    request["executing_model"] = json!("openai:demo");
    request["reviewing_model"] = json!("openai:demo");
    let (status, paused) = rig.post("/agent", request).await;
    assert_eq!(status, StatusCode::OK, "{paused}");
    std::fs::write(&policy, r#"{"default":"local_only"}"#).unwrap();
    let approve = json!({
        "run_id": paused["run_id"].as_str().unwrap(),
        "approval_token": paused["approval"]["token"].as_str().unwrap(),
        "approved": true,
        "executing_model": "llamacpp:demo",
        "reviewing_model": "llamacpp:demo"
    });
    rig.requests.lock().unwrap().clear();
    let (status, body) = rig.post("/agent/resume", approve).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!rig.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn local_only_rechecks_the_model_before_resuming_an_approved_run() {
    let rig = Rig::start(true).await;
    let mut request = agent_request();
    request["human_in_loop"] = json!(true);
    let (status, paused) = rig.post("/agent", request).await;
    assert_eq!(status, StatusCode::OK);
    let token = paused["approval"]["token"].as_str().unwrap();
    let approve = json!({"run_id":paused["run_id"],"approval_token":token,"approved":true});
    rig.select(false);
    rig.requests.lock().unwrap().clear();
    let (status, _) = rig.post("/agent/resume", approve.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(rig.requests.lock().unwrap().is_empty());
    rig.select(true);
    let (status, _) = rig.post("/agent/resume", approve).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn ollama_alias_that_turns_remote_cannot_receive_the_next_document() {
    let rig = Rig::fixture(json!([{"name":"alias"}])).await;
    rig.load("alias").await;
    assert!(rig.runtime.models.model_on_this_device().is_some());
    *rig.tags.lock().unwrap() = json!([{"name":"alias","remote_host":"https://cloud.invalid"}]);
    let meta = rig.upload(true).await;
    assert!(rig.requests.lock().unwrap().is_empty());
    assert_eq!(meta["extracted"]["extractor"], "rules-native");
}

#[tokio::test]
async fn a_scoped_agent_restriction_survives_fallback_to_a_separate_worker() {
    let rig = Rig::start(false).await;
    std::fs::write(
        rig.dir.path().join("network_boundary.json"),
        r#"{"default":"cloud_allowed","users":{"owner@fixture.local":"local_only"}}"#,
    )
    .unwrap();
    let (state, tokens) = product_controls::product_with_worker(
        rig.dir.path(),
        &["owner@fixture.local"],
        &rig.worker,
    );
    let bind = AgentBindState::from_product(&state);
    let app =
        product_router(&state).layer(axum::middleware::from_fn_with_state(bind, bind_agent_run));
    let (status, _, _) = product_controls::request(
        &app,
        axum::http::Method::POST,
        "/agent",
        &tokens[0],
        None,
        agent_request(),
    )
    .await;
    assert!(rig.requests.lock().unwrap().is_empty(), "{status}");
    assert_eq!(status, StatusCode::FORBIDDEN);
    rig.select(true);
    let (status, _, _) = product_controls::request(
        &app,
        axum::http::Method::POST,
        "/agent",
        &tokens[0],
        None,
        agent_request(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!rig.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_model_reloaded_under_the_same_id_cannot_receive_a_pending_private_request() {
    use lattice_backends::runtime::Generation;
    let rig = Rig::fixture(json!([{"name":"alias"}])).await;
    rig.load("alias").await;
    let mut request = Generation::chat(PRIVATE);
    request.model_id = rig.runtime.models.model_on_this_device();
    assert!(request.model_id.is_some());
    *rig.tags.lock().unwrap() = json!([{"name":"alias","remote_model":"cloud-model"}]);
    rig.load("alias").await;
    assert_eq!(request.model_id, rig.runtime.models.current_model());
    let runtime = &rig.runtime.models;
    assert_eq!(
        runtime
            .generate_checked(&request, None, true)
            .await
            .unwrap_err()
            .status,
        403
    );
    assert_eq!(
        runtime
            .stream_checked(&request, true, |_| true)
            .await
            .unwrap_err()
            .status,
        403
    );
    assert!(rig.requests.lock().unwrap().is_empty());
}
