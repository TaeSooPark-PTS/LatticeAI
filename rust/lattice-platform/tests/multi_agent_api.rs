use std::collections::HashMap;

use lattice_auth::{AuthConfig, AuthState};
use lattice_platform_tools::toolsurface::agents::{router, AgentsState};
use serde_json::{json, Value};
use tokio::net::TcpListener;

#[tokio::test]
async fn multi_agent_run_detail_and_sse_stream_complete_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), None));
    let state = AgentsState::new(auth, dir.path());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });
    let origin = format!("http://{addr}");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let started = client
        .post(format!("{origin}/agents/api/multi-agent/run"))
        .json(&json!({
            "run_id": "ma-test-1",
            "goal": "Audit v15 native tools",
            "roles": ["researcher", "planner", "builder", "reviewer", "verifier"],
            "wait": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(started.status(), 200);
    let body: Value = started.json().await.unwrap();
    assert_eq!(body["run"]["run_id"], "ma-test-1");
    assert_eq!(body["run"]["status"], "completed");
    assert_eq!(body["run"]["roles"].as_array().unwrap().len(), 5);

    let detail = client
        .get(format!("{origin}/agents/api/multi-agent/runs/ma-test-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(detail.status(), 200);
    let detail_json: Value = detail.json().await.unwrap();
    assert_eq!(detail_json["run"]["status"], "completed");
    assert!(detail_json["run"]["final_answer"].as_str().is_some());

    let listed = client
        .get(format!("{origin}/agents/api/multi-agent/runs"))
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status(), 200);
    let list_json: Value = listed.json().await.unwrap();
    assert_eq!(list_json["runs"].as_array().unwrap().len(), 1);

    let sse = client
        .get(format!(
            "{origin}/agents/api/multi-agent/runs/ma-test-1/events"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status(), 200);
    let sse_text = sse.text().await.unwrap();
    assert!(sse_text.contains("event: snapshot"));
    assert!(sse_text.contains("ma-test-1"));

    handle.abort();
}
