use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::Json;
use axum::routing::get;
use axum::Router;
use lattice_base::inference::worker::WorkerSeamClient;
use lattice_platform::modelops::models_catalog::{self, ModelsCatalogState};
use lattice_platform::modelops::setup::{self, SetupState};
use lattice_platform::workspaceos::workspace::{self, WorkspaceState};
use lattice_platform_agent::toolsurface::agents::{self, AgentsState};
use lattice_platform_agent::toolsurface::computer_use::{self, ComputerUseState};
use serde_json::{json, Value};

#[allow(dead_code)]
#[path = "models_catalog_support/mod.rs"]
mod support;

async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr: SocketAddr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app.into_make_service()).await;
    });
    (format!("http://{addr}"), handle)
}

#[derive(Debug)]
struct GrantedPointer;

impl lattice_agent::tools::pointer::PointerActuator for GrantedPointer {
    fn status(&self) -> Value {
        json!({"available": true, "mode": "native"})
    }

    fn actuate<'a>(
        &'a self,
        _intent: &'a str,
        _event: lattice_harness_api::computer::InputEvent,
    ) -> lattice_agent::tools::pointer::PointerFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

async fn fake_worker() -> (WorkerSeamClient, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/models",
            get(|| async {
                Json(json!({
                    "current": "mlx-community/gemma-4-e2b-it-4bit",
                    "loaded": ["mlx-community/gemma-4-e2b-it-4bit"],
                    "engines": [{"id": "local_mlx", "installed": true}],
                    "recommended": [{
                        "id": "mlx-community/gemma-4-e2b-it-4bit",
                        "name": "Gemma 4 E2B",
                        "family": "Gemma 4",
                        "recommended_default": true,
                        "display_priority": 10,
                        "hardware": {"min_ram_gb": 8.0, "recommended_ram_gb": 8.0}
                    }],
                    "registry": {"version": "5.2.0", "verified_count": 1, "verified": []}
                }))
            }),
        )
        .route(
            "/worker/sysinfo",
            get(move || async move {
                Json(json!({
                    "mlx_available": true,
                    "gpu_mem_gb": 1.0,
                    "gpu_mem_pct": 6.0,
                    "total_bytes": 16u64 * 1024 * 1024 * 1024,
                    "detail": null,
                    "python_version": "3.12.0"
                }))
            }),
        );
    let (origin, handle) = serve(app).await;
    (
        WorkerSeamClient::new(&origin).expect("worker client"),
        handle,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn onboarding_model_recommendations_fill_from_the_probe() {
    let install = support::Install::start();
    let (worker, handle) = fake_worker().await;
    let state = WorkspaceState::new(install.auth.clone(), install.data_dir()).with_worker(worker);
    let (origin, app) = serve(workspace::router(state)).await;
    let answer = support::issue(
        &origin,
        "GET",
        "/workspace/onboarding/model-recommendations",
        &json!({}),
        &json!({"cookie": "session:owner", "origin": "http://127.0.0.1:4825"}),
        &Value::Null,
        &install,
    )
    .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let body: Value = serde_json::from_str(&answer.body).unwrap();
    assert_ne!(
        body["environment"]["os"].as_str().unwrap_or("unknown"),
        "unknown",
        "{}",
        answer.body
    );
    assert!(
        body["environment"]["ram_gb"].as_u64().is_some(),
        "{}",
        answer.body
    );
    assert_eq!(
        body["catalog"]["top_pick"]["id"], "mlx-community/gemma-4-e2b-it-4bit",
        "{}",
        answer.body
    );
    assert_eq!(body["catalog"]["engine_available"], true, "{}", answer.body);
    handle.abort();
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn recommendations_fill_from_the_worker_catalog() {
    let install = support::Install::start();
    let (worker, handle) = fake_worker().await;
    let state =
        ModelsCatalogState::new(install.auth.clone(), install.data_dir()).with_worker(worker);
    let (origin, app) = serve(models_catalog::router(state)).await;
    let answer = support::issue(
        &origin,
        "GET",
        "/models/recommendations",
        &json!({"engine": "local_mlx"}),
        &json!({"cookie": "session:owner", "origin": "http://127.0.0.1:4825"}),
        &Value::Null,
        &install,
    )
    .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let body: Value = serde_json::from_str(&answer.body).unwrap();
    assert!(body["recommendations"]["engine_available"]
        .as_bool()
        .unwrap());
    assert_eq!(
        body["recommendations"]["top_pick"]["id"],
        "mlx-community/gemma-4-e2b-it-4bit"
    );
    assert!(body["profile"]["ram_gb"].as_u64().is_some());
    handle.abort();
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn recommendations_degrade_when_the_worker_is_absent() {
    let install = support::Install::start();
    let state = ModelsCatalogState::new(install.auth.clone(), install.data_dir());
    let (origin, app) = serve(models_catalog::router(state)).await;
    let answer = support::issue(
        &origin,
        "GET",
        "/models/recommendations",
        &json!({}),
        &json!({"cookie": "session:owner", "origin": "http://127.0.0.1:4825"}),
        &Value::Null,
        &install,
    )
    .await;
    let body: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(body["recommendations"]["top_pick"], Value::Null);
    assert_eq!(
        body["recommendations"]["reason"],
        "worker is not configured"
    );
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_scan_verify_is_not_vacuous() {
    let install = support::Install::start();
    let state = SetupState::new(install.auth.clone(), install.data_dir());
    let (origin, app) = serve(setup::router(state)).await;
    let answer = support::issue(
        &origin,
        "GET",
        "/setup/scan",
        &json!({}),
        &json!({"cookie": "session:owner", "origin": "http://127.0.0.1:4825"}),
        &Value::Null,
        &install,
    )
    .await;
    let body: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(body["zero_config"]["verify"]["all_pass"], false);
    assert!(body["environment"]["ram_gb"].as_u64().is_some());
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_install_brew_is_manual_not_complete_theatre() {
    let install = support::Install::start();
    let state = SetupState::new(install.auth.clone(), install.data_dir());
    let (origin, app) = serve(setup::router(state)).await;
    let answer = support::issue(
        &origin,
        "POST",
        "/setup/install",
        &json!({}),
        &json!({
            "cookie": "session:owner",
            "origin": "http://127.0.0.1:4825",
            "content-type": "application/json"
        }),
        &json!({"items": [{"id": "mlx", "name": "MLX", "action": {"type": "brew"}}]}),
        &install,
    )
    .await;
    assert!(
        answer.body.contains("\"status\": \"manual\""),
        "{}",
        answer.body
    );
    assert!(answer.body.contains("brew install mlx"), "{}", answer.body);
    assert!(answer.body.contains("manual=1"), "{}", answer.body);
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_install_consented_pip_version_executes() {
    let install = support::Install::start();
    let state = SetupState::new(install.auth.clone(), install.data_dir());
    let (origin, app) = serve(setup::router(state)).await;
    let answer = support::issue(
        &origin,
        "POST",
        "/setup/install",
        &json!({}),
        &json!({
            "cookie": "session:owner",
            "origin": "http://127.0.0.1:4825",
            "content-type": "application/json"
        }),
        &json!({
            "execute": ["pip"],
            "items": [{
                "id": "pip",
                "name": "pip",
                "action": {"type": "pip", "verb": "version"}
            }]
        }),
        &install,
    )
    .await;
    assert!(
        answer.body.contains("\"status\": \"done\""),
        "{}",
        answer.body
    );
    assert!(
        answer.body.contains("\"status\": \"progress\""),
        "stdout must stream as progress frames: {}",
        answer.body
    );
    assert!(answer.body.contains("done=1"), "{}", answer.body);
    assert!(
        !answer.body.contains("\"status\": \"manual\""),
        "consented pip must not stay manual: {}",
        answer.body
    );
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_install_unconsented_pip_stays_manual() {
    let install = support::Install::start();
    let state = SetupState::new(install.auth.clone(), install.data_dir());
    let (origin, app) = serve(setup::router(state)).await;
    let answer = support::issue(
        &origin,
        "POST",
        "/setup/install",
        &json!({}),
        &json!({
            "cookie": "session:owner",
            "origin": "http://127.0.0.1:4825",
            "content-type": "application/json"
        }),
        &json!({"items": [{"id": "mlx", "name": "MLX", "action": {"type": "pip"}}]}),
        &install,
    )
    .await;
    assert!(
        answer.body.contains("\"status\": \"manual\""),
        "{}",
        answer.body
    );
    assert!(answer.body.contains("pip3 install mlx"), "{}", answer.body);
    assert!(answer.body.contains("manual=1"), "{}", answer.body);
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_install_non_allowlisted_id_is_refused() {
    let install = support::Install::start();
    let state = SetupState::new(install.auth.clone(), install.data_dir());
    let (origin, app) = serve(setup::router(state)).await;
    let answer = support::issue(
        &origin,
        "POST",
        "/setup/install",
        &json!({}),
        &json!({
            "cookie": "session:owner",
            "origin": "http://127.0.0.1:4825",
            "content-type": "application/json"
        }),
        &json!({
            "execute": ["curl", "not-a-plan-item"],
            "items": [{"id": "curl", "name": "curl", "action": {"type": "apt"}}]
        }),
        &install,
    )
    .await;
    assert!(
        answer
            .body
            .contains("refused: not an allowlisted brew/pip/uv item"),
        "{}",
        answer.body
    );
    assert!(
        !answer.body.contains("\"status\": \"done\""),
        "apt must not execute: {}",
        answer.body
    );
    assert!(answer.body.contains("failed=2"), "{}", answer.body);
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn computer_use_reads_the_native_pointer_status() {
    let install = support::Install::start();
    let state = ComputerUseState::new(
        Arc::clone(&install.auth),
        Some(Arc::new(GrantedPointer)),
        install.data_dir().to_path_buf(),
    );
    let (origin, app) = serve(computer_use::router(state)).await;
    let answer = support::issue(
        &origin,
        "GET",
        "/cu/status",
        &json!({}),
        &json!({"cookie": "session:owner", "origin": "http://127.0.0.1:4825"}),
        &Value::Null,
        &install,
    )
    .await;
    let body: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(body["available"], true);
    assert_eq!(body["mode"], "native");
    let moved = support::issue(
        &origin,
        "POST",
        "/cu/move",
        &json!({}),
        &json!({
            "cookie": "session:owner",
            "origin": "http://127.0.0.1:4825",
            "content-type": "application/json"
        }),
        &json!({"x": 12, "y": 34}),
        &install,
    )
    .await;
    assert_eq!(moved.status, 200, "{}", moved.body);
    let moved: Value = serde_json::from_str(&moved.body).unwrap();
    assert_eq!(moved["result"], json!({"action": "move", "x": 12, "y": 34}));
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_eval_runs_static_cases_and_404s_unknown_skills() {
    let install = support::Install::start();
    let skills = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let state =
        AgentsState::new(Arc::clone(&install.auth), install.data_dir()).with_skills_root(skills);
    let (origin, app) = serve(agents::router(state)).await;
    let missing = support::issue(
        &origin,
        "POST",
        "/agent/eval",
        &json!({}),
        &json!({
            "cookie": "session:owner",
            "origin": "http://127.0.0.1:4825",
            "content-type": "application/json"
        }),
        &json!({"skill": "not-a-skill"}),
        &install,
    )
    .await;
    assert_eq!(missing.status, 404, "{}", missing.body);

    let found = support::issue(
        &origin,
        "POST",
        "/agent/eval",
        &json!({}),
        &json!({
            "cookie": "session:owner",
            "origin": "http://127.0.0.1:4825",
            "content-type": "application/json"
        }),
        &json!({"skill": "code_review"}),
        &install,
    )
    .await;
    assert_eq!(found.status, 200, "{}", found.body);
    let body: Value = serde_json::from_str(&found.body).unwrap();
    assert_eq!(body["skill"], "code_review");
    let cases = body["cases"].as_array().unwrap();
    assert!(cases
        .iter()
        .any(|row| row["id"] == "empty_target" && row["verdict"] == "pass"));
    assert!(cases
        .iter()
        .any(|row| row["id"] == "snippet_review" && row["verdict"] == "requires_model"));
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_health_is_ready_when_a_model_is_loaded() {
    let install = support::Install::start();
    let (worker, handle) = fake_worker().await;
    let mut state =
        AgentsState::new(Arc::clone(&install.auth), install.data_dir()).with_worker(worker);
    state.model_loaded = true;
    let (origin, app) = serve(agents::router(state)).await;
    let answer = support::issue(
        &origin,
        "GET",
        "/agents/api/runtime/health",
        &json!({}),
        &json!({"cookie": "session:owner", "origin": "http://127.0.0.1:4825"}),
        &Value::Null,
        &install,
    )
    .await;
    let body: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(body["ready"], true);
    assert_eq!(body["loop_surface"], "POST /agents/api/run");
    handle.abort();
    app.abort();
}

#[tokio::test]
async fn computer_refuses_unexecuted_actions_without_echoing_input() {
    let install = support::Install::start();
    let state = ComputerUseState::new(install.auth.clone(), None, install.data_dir().to_owned());
    let (origin, app) = serve(computer_use::router(state)).await;
    for (path, body, status) in [
        ("/cu/type", json!({"text":"private-value"}), 503),
        (
            "/cu/agent",
            json!({"task":"open Chrome private-value"}),
            501,
        ),
        ("/cu/open_app", json!({"app":"private-value"}), 501),
        (
            "/cu/open_url",
            json!({"url":"https://private-value.test"}),
            501,
        ),
    ] {
        let answer=support::issue(&origin,"POST",path,&json!({}),&json!({"cookie":"session:owner","origin":"http://127.0.0.1:4825","content-type":"application/json"}),&body,&install).await;
        assert_eq!(answer.status, status, "{}", answer.body);
        assert!(!answer.body.contains("private-value"));
        let response: Value = serde_json::from_str(&answer.body).unwrap();
        assert_eq!(response["status"], "error");
        assert!(response["error"]["remediation_steps"].is_array());
    }
    app.abort();
}

#[test]
fn runtime_plugins_and_native_only_desktop_dispatch() {
    let install = support::Install::start();
    let plugins = lattice_platform_agent::toolsurface::plugins::PluginsState::new(
        install.auth.clone(),
        install.data_dir(),
    );
    assert_eq!(plugins.plugins_dir, install.data_dir().join("plugins"));
    let source = include_str!("../src/toolsurface/computer_use.rs");
    for bypass in [
        "LATTICEAI_COMPUTER_BRIDGE_URL",
        "bridge_act",
        "bridge_configured",
    ] {
        assert!(!source.contains(bypass));
    }
}

#[derive(Debug)]
struct UnavailablePointer;

impl lattice_agent::tools::pointer::PointerActuator for UnavailablePointer {
    fn status(&self) -> Value {
        json!({"available":false})
    }
    fn actuate<'a>(
        &'a self,
        _: &'a str,
        _: lattice_harness_api::computer::InputEvent,
    ) -> lattice_agent::tools::pointer::PointerFuture<'a> {
        panic!("unavailable actuator must not receive events")
    }
}

#[tokio::test]
async fn unavailable_actuator_rejects_motion_before_dispatch() {
    let install = support::Install::start();
    let state = ComputerUseState::new(
        install.auth.clone(),
        Some(Arc::new(UnavailablePointer)),
        install.data_dir().to_owned(),
    );
    let (origin, app) = serve(computer_use::router(state)).await;
    let answer=support::issue(&origin,"POST","/cu/move",&json!({}),&json!({"cookie":"session:owner","origin":"http://127.0.0.1:4825","content-type":"application/json"}),&json!({"x":12,"y":34}),&install).await;
    assert_eq!(answer.status, 503, "{}", answer.body);
    app.abort();
}
