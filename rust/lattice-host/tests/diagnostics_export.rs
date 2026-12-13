mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::{
    client, fake_worker_allowlist, test_agent_root, FakeWorker, FixedProvider, TestGateway,
};
use lattice_host::gateway::GatewayState;

#[tokio::test]
async fn the_diagnostics_export_downloads_a_redacted_bundle() {
    let worker = FakeWorker::start().await;
    worker.set_posture(false, false);
    let root = test_agent_root("diagnostics-export");
    let state = GatewayState::new(Arc::new(FixedProvider::new(worker.origin(), worker.port())))
        .expect("gateway state")
        .with_allowlist(fake_worker_allowlist())
        .with_db_path(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("no-such-brain.sqlite"))
        .with_agent_root(root);
    let gateway = TestGateway::start_with_state(state).await;

    let response = client()
        .get(gateway.url("/host/diagnostics/export"))
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), 200);
    let disposition = response
        .headers()
        .get("content-disposition")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(disposition.starts_with("attachment; filename=\"lattice-diagnostics-"));
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let body: serde_json::Value = response.json().await.expect("json");
    assert_eq!(body["schema_version"], "lattice.host.diagnostics-export.v1");
    assert_eq!(body["redacted"], true);
    assert_eq!(body["platform"]["os"], std::env::consts::OS);
    assert!(body["hnsw_cache"]["incremental_syncs"].is_u64());
    assert!(body["log"]["lines"].is_array());

    gateway.stop().await;
    worker.shutdown();
}
