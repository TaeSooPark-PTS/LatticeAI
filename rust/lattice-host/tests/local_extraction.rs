#[path = "common/product_controls.rs"]
mod product_controls;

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
}

impl Rig {
    async fn start(local: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let provider = Router::new().route(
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
        let runtime = Arc::new(NativeRuntime::new(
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
        ));
        let worker = listen(router(Arc::clone(&runtime))).await;
        let rig = Self {
            dir,
            runtime,
            worker,
            requests,
            base_url,
        };
        rig.select(local);
        rig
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
