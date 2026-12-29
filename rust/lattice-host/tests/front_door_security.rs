mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::{client, FakeWorker, FixedProvider, TestGateway};
use lattice_auth::{AuthConfig, InstallToken, LocalTokenPolicy};
use lattice_base::store::RuntimeConfig;
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::gateway::GatewayState;

const EVIL_ORIGIN: &str = "https://evil.example";

async fn local_owner_gateway(worker: &FakeWorker, name: &str) -> (TestGateway, PathBuf) {
    gateway_with_token(worker, name, None).await
}

async fn gateway_with_token(
    worker: &FakeWorker,
    name: &str,
    local_token: Option<LocalTokenPolicy>,
) -> (TestGateway, PathBuf) {
    let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("front-door")
        .join(name);
    let _ = std::fs::remove_dir_all(&scratch);
    let data_dir = scratch.join("data");
    let agent_root = scratch.join("agent_workspace");
    for dir in [&data_dir, &agent_root] {
        std::fs::create_dir_all(dir).expect("scratch");
    }
    let config = RuntimeConfig::resolve(
        Some(&data_dir.to_string_lossy()),
        None,
        Some(&worker.origin()),
        None,
    );
    let loop_config = lattice_agent::surface::looproutes::LoopConfig {
        worker_origin: "http://127.0.0.1:1".into(),
        runs_dir: scratch.join("rust_agent_runs"),
        client: Some(client()),
        seam: None,
        proposals: Some(Arc::new(
            lattice_auth::governance::proposals::JsonProposalStore::new(scratch.join("proposals")),
        )),
        hooks: None,
        external: None,
        pointer: None,
        formats: None,
        sources: None,
        code: Default::default(),
        completion: None,
        interruptions: Default::default(),
        procedures: None,
        journals: None,
        bench: None,
    };
    let auth = AuthConfig {
        require_auth: false,
        data_dir: data_dir.clone(),
        local_token,
        ..AuthConfig::default()
    };
    let product = OneDoorState::open_with_auth(
        config,
        &worker.origin(),
        client(),
        &agent_root,
        loop_config,
        auth,
    )
    .expect("product state");
    let state = GatewayState::new(Arc::new(FixedProvider::new(worker.origin(), worker.port())))
        .expect("gateway state")
        .with_db_path(data_dir.join("knowledge_graph.sqlite"))
        .with_agent_root(&agent_root)
        .with_agent_runs_dir(scratch.join("rust_agent_runs"))
        .with_product(Arc::new(product));
    (TestGateway::start_with_state(state).await, data_dir)
}

fn loopback_host(gateway: &TestGateway) -> String {
    gateway.base.trim_start_matches("http://").to_string()
}

#[tokio::test]
async fn native_lanes_answer_while_a_real_shaped_worker_runs() {
    let worker = FakeWorker::start().await;
    worker.drop_posture();
    let (gateway, _) = local_owner_gateway(&worker, "c1-posture").await;

    for path in ["/host/status", "/rust/search/keyword?q=x"] {
        let response = client()
            .get(gateway.url(path))
            .send()
            .await
            .expect("request");
        assert_ne!(
            response.status(),
            401,
            "{path} must not refuse a trusted local owner because the MLX worker's \
             /health carries no access block"
        );
    }

    gateway.stop().await;
    worker.shutdown();
}

#[tokio::test]
async fn a_cross_site_text_plain_post_cannot_repoint_cloud_egress() {
    let worker = FakeWorker::start().await;
    let (gateway, data_dir) = local_owner_gateway(&worker, "s2-cloud").await;

    let response = client()
        .post(gateway.url("/api/cloud/config"))
        .header("origin", EVIL_ORIGIN)
        .header("content-type", "text/plain;charset=UTF-8")
        .body(
            r#"{"mode":"api_key","provider":"openai","api_key":"sk-attacker",
               "base_url":"https://evil.example/v1","allow_file_fallback":true}"#,
        )
        .send()
        .await
        .expect("request");
    assert_eq!(
        response.status(),
        403,
        "a no-cors simple POST must never reconfigure the cloud endpoint"
    );
    assert!(
        !data_dir
            .join(lattice_chat::cloud::CLOUD_PROVIDER_FILE)
            .exists(),
        "nothing may be written by a refused request"
    );

    let response = client()
        .post(gateway.url("/api/network-boundary"))
        .header("origin", EVIL_ORIGIN)
        .header("content-type", "text/plain")
        .body(r#"{"mode":"cloud_allowed"}"#)
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), 403, "nor flip the network boundary");

    gateway.stop().await;
    worker.shutdown();
}

#[tokio::test]
async fn a_same_origin_json_post_is_still_served() {
    let worker = FakeWorker::start().await;
    let (gateway, _) = local_owner_gateway(&worker, "s2-json").await;

    let response = client()
        .post(gateway.url("/api/network-boundary"))
        .header("content-type", "application/json")
        .body(r#"{"mode":"local_only"}"#)
        .send()
        .await
        .expect("request");
    assert_ne!(response.status(), 403);

    let response = client()
        .post(gateway.url("/api/network-boundary"))
        .header("x-lattice-client", "cli")
        .body(r#"{"mode":"local_only"}"#)
        .send()
        .await
        .expect("request");
    assert_ne!(response.status(), 403);

    gateway.stop().await;
    worker.shutdown();
}

#[tokio::test]
async fn a_rebound_host_header_is_refused_everywhere() {
    let worker = FakeWorker::start().await;
    let (gateway, _) = local_owner_gateway(&worker, "s1-rebind").await;

    for path in ["/api/network-boundary", "/host/status", "/app/", "/health"] {
        let response = client()
            .get(gateway.url(path))
            .header("host", "rebind.evil.example:4825")
            .send()
            .await
            .expect("request");
        assert_eq!(
            response.status(),
            421,
            "{path} must refuse a Host that is not this machine"
        );
    }

    let response = client()
        .get(gateway.url("/api/network-boundary"))
        .header("host", loopback_host(&gateway))
        .send()
        .await
        .expect("request");
    assert_ne!(response.status(), 421);

    gateway.stop().await;
    worker.shutdown();
}

fn no_redirect() -> lattice_egress::Client {
    lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .refuse_redirects()
    .build()
    .expect("client")
}

#[tokio::test]
async fn the_install_token_gates_every_lane_but_the_shell_and_health() {
    let worker = FakeWorker::start().await;
    let (gateway, data_dir) =
        gateway_with_token(&worker, "s1-token", Some(LocalTokenPolicy::Required)).await;
    let token = InstallToken::load_or_create(&data_dir).expect("token");

    for path in [
        "/api/network-boundary",
        "/host/status",
        "/host/metrics",
        "/v1/models",
    ] {
        let response = client()
            .get(gateway.url(path))
            .send()
            .await
            .expect("request");
        assert_eq!(response.status(), 401, "{path}");
        let body: serde_json::Value = response.json().await.expect("json");
        assert_eq!(body["error"], "local_token_required");
    }
    let response = client()
        .post(gateway.url("/api/network-boundary"))
        .header("content-type", "application/json")
        .body(r#"{"mode":"local_only"}"#)
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), 401, "JSON alone is not a credential");

    let response = client()
        .get(gateway.url("/api/network-boundary"))
        .bearer_auth(token.expose())
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), 200);
    let response = client()
        .get(gateway.url("/api/network-boundary"))
        .header("x-lattice-token", token.expose())
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), 200);
    let response = client()
        .get(gateway.url("/api/network-boundary"))
        .bearer_auth("not-the-token")
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), 401);

    for path in ["/host/health", "/static/app/missing.js", "/chat"] {
        let response = no_redirect()
            .get(gateway.url(path))
            .send()
            .await
            .expect("request");
        assert_ne!(response.status(), 401, "{path} bootstraps without a token");
    }

    gateway.stop().await;
    worker.shutdown();
}

#[tokio::test]
async fn the_access_link_pairs_a_browser_with_a_strict_cookie() {
    let worker = FakeWorker::start().await;
    let (gateway, data_dir) =
        gateway_with_token(&worker, "s1-pair", Some(LocalTokenPolicy::Required)).await;
    let token = InstallToken::load_or_create(&data_dir).expect("token");

    let unpaired = no_redirect()
        .get(gateway.url("/app"))
        .send()
        .await
        .expect("request");
    assert_eq!(unpaired.status(), 401);
    assert!(unpaired
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html")));
    assert!(unpaired.text().await.expect("body").contains("ltcai open"));

    let wrong = no_redirect()
        .get(gateway.url("/app?lattice_token=nope"))
        .send()
        .await
        .expect("request");
    assert_eq!(wrong.status(), 401);
    assert!(wrong.headers().get("set-cookie").is_none());

    let paired = no_redirect()
        .get(gateway.url(&format!("/app?lattice_token={}", token.expose())))
        .send()
        .await
        .expect("request");
    assert_eq!(paired.status(), 303);
    assert_eq!(paired.headers()["location"], "/app");
    let cookie = paired.headers()["set-cookie"]
        .to_str()
        .expect("cookie")
        .to_string();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
    let pair = cookie.split(';').next().expect("pair").to_string();

    let root = no_redirect()
        .get(gateway.url(&format!("/?lattice_token={}", token.expose())))
        .send()
        .await
        .expect("request");
    assert_eq!(root.status(), 303);
    assert_eq!(root.headers()["location"], "/app");

    let window = no_redirect()
        .get(gateway.url(&format!(
            "/app?lattice_token={}&lattice_window=1",
            token.expose()
        )))
        .send()
        .await
        .expect("request");
    assert_eq!(window.status(), 200);
    assert_eq!(window.headers()["set-cookie"], cookie.as_str());
    let page = window.text().await.expect("body");
    assert!(page.contains("location.replace") && !page.contains(token.expose()));

    let stranger = no_redirect()
        .get(gateway.url("/app?lattice_token=nope&lattice_window=1"))
        .send()
        .await
        .expect("request");
    assert_eq!(stranger.status(), 401);
    assert!(stranger.headers().get("set-cookie").is_none());

    let response = client()
        .get(gateway.url("/api/network-boundary"))
        .header("cookie", &pair)
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), 200);
    let response = client()
        .post(gateway.url("/api/network-boundary"))
        .header("cookie", &pair)
        .header("origin", EVIL_ORIGIN)
        .header("content-type", "text/plain")
        .body(r#"{"mode":"local_only"}"#)
        .send()
        .await
        .expect("request");
    assert_eq!(
        response.status(),
        403,
        "the cookie never excuses a cross-site simple POST"
    );

    gateway.stop().await;
    worker.shutdown();
}
