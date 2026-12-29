//! The product with a worker that has nothing but its MLX routes, as the shipped one does.

#[path = "common/product_controls.rs"]
mod product_controls;

use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use lattice_backends::runtime::registry::LoadedModel;
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::gateway::product::product_router;
use lattice_host::worker_gateway::runtime_api::NativeRuntime;
use serde_json::{json, Value};
use tower::ServiceExt;

const MODEL: &str = "mlx-community/sample-4bit";
const ANSWER: &str = "The tide turns at noon.";

type Asked = Arc<Mutex<Vec<(String, Value)>>>;

async fn mlx_worker(asked: Asked, request: Request) -> Response {
    let path = request.uri().path().to_string();
    let bytes = to_bytes(request.into_body(), 1 << 20).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or_default();
    asked.lock().unwrap().push((path.clone(), body));
    match path.as_str() {
        "/mlx/stream" => {
            let (first, second) = ANSWER.split_at(9);
            let frames = [json!({"text": first}), json!({"text": second})]
                .map(|frame| format!("data: {frame}\n\n"))
                .concat();
            format!("{frames}data: [DONE]\n\n").into_response()
        }
        "/mlx/generate" => Json(json!({"text": ANSWER})).into_response(),
        "/health" => Json(json!({"status": "ok", "worker": "mlx"})).into_response(),
        "/mlx/sysinfo" => Json(json!({"mlx_available": true})).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    state: OneDoorState,
    token: String,
    asked: Asked,
}

impl Rig {
    async fn start(loaded: bool) -> Self {
        let asked = Asked::default();
        let seen = Arc::clone(&asked);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let worker =
            Router::new().fallback(move |request: Request| mlx_worker(Arc::clone(&seen), request));
        tokio::spawn(async move { axum::serve(listener, worker).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let (state, tokens) =
            product_controls::product_with_worker(dir.path(), &["owner@fixture.local"], &origin);
        let runtime = NativeRuntime::new(
            Arc::clone(&state.auth),
            dir.path().to_path_buf(),
            HttpClientSpec::new(HttpPurpose::LocalWorker)
                .bypass_proxy()
                .build()
                .unwrap(),
            Arc::new(move || Some(origin.clone())),
            Arc::new(|| true),
        );
        if loaded {
            runtime.models.registry().insert(
                MODEL,
                LoadedModel::Mlx {
                    model_id: MODEL.into(),
                    loader_kind: "mlx_lm".into(),
                },
            );
        }
        Self {
            state: state.with_native_runtime(Arc::new(runtime)),
            token: tokens[0].clone(),
            asked,
            _dir: dir,
        }
    }

    async fn chat(&self, stream: bool) -> (StatusCode, String) {
        let body = json!({"message": "When does the tide turn?", "stream": stream});
        let request = Request::post("/chat")
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = product_router(&self.state).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    fn paths(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.iter().map(|(path, _)| path.clone()).collect()
    }
}

#[tokio::test]
async fn chat_answers_with_a_loaded_mlx_model() {
    let rig = Rig::start(true).await;
    let (status, body) = rig.chat(false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains(ANSWER), "{body}");
    let (status, body) = rig.chat(true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("The tide ") && body.contains("turns at noon."));
    // WHY: a chat waits until its message is in the graph, so the model may not be asked for that.
    let mut paths = rig.paths();
    paths.retain(|path| path.starts_with("/mlx/") && path != "/mlx/sysinfo");
    assert_eq!(paths, ["/mlx/stream"; 2]);
}

#[tokio::test]
async fn chat_without_a_model_still_asks_for_one() {
    let rig = Rig::start(false).await;
    let (status, body) = rig.chat(false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("no_model_loaded"), "{body}");
    let models = rig.state.seam.get_json("/models").await.unwrap();
    assert_eq!(
        models,
        json!({"loaded": [], "external_models": [], "current": null}),
        "the full list checks every installed model file, which no answer can wait for"
    );
    assert!(!rig.paths().contains(&"/models".to_string()));
}

#[tokio::test]
async fn the_host_answers_its_own_questions_about_the_model() {
    let rig = Rig::start(true).await;
    let models = rig.state.seam.get_json("/models").await.unwrap();
    assert_eq!(models["current"], MODEL);
    let info = rig.state.seam.get_json("/worker/sysinfo").await.unwrap();
    assert_eq!(info["capabilities"]["local_model_id"], MODEL);
    assert_eq!(info["capabilities"]["llm_extraction_ready"], false);
    let turn = json!({"message": "hello", "model_id": MODEL});
    let answer = rig.state.seam.post_json("/agent/llm", &turn).await.unwrap();
    assert_eq!(answer["text"], ANSWER);
    let refused = rig
        .state
        .seam
        .post_json("/agent/llm", &json!({"message": 7}))
        .await
        .unwrap_err();
    assert_eq!(refused.status(), Some(422));
}
