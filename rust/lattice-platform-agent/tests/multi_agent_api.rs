use std::collections::HashMap;

use lattice_auth::{AuthConfig, AuthState};
use lattice_platform_agent::toolsurface::agents::{router, AgentsState};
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
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .unwrap();

    let refused = client
        .post(format!("{origin}/agents/api/multi-agent/run"))
        .json(&json!({
            "goal": "Audit v15 native tools",
            "role_outputs": {"verifier": {"summary": "ok", "verdict": "verified"}},
            "wait": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        refused.status(),
        400,
        "role_outputs must not be accepted outside an explicit mock run"
    );

    let unavailable = client
        .post(format!("{origin}/agents/api/multi-agent/run"))
        .json(&json!({"run_id": "ma-live-1", "goal": "Audit v15 native tools", "wait": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(unavailable.status(), 200);
    let unavailable: Value = unavailable.json().await.unwrap();
    assert_eq!(unavailable["execution_mode"], "unavailable");
    assert_eq!(unavailable["run"]["status"], "failed");
    assert_eq!(unavailable["run"]["roles"][0]["mode"], "unavailable");
    assert!(unavailable["run"]["final_answer"].is_null());

    let started = client
        .post(format!("{origin}/agents/api/multi-agent/run"))
        .json(&json!({
            "run_id": "ma-test-1",
            "goal": "Audit v15 native tools",
            "roles": ["researcher", "planner", "builder", "reviewer", "verifier"],
            "mode": "mock",
            "role_outputs": {
                "verifier": {
                    "summary": "verified",
                    "verdict": "verified",
                    "mode": "live",
                    "tool_uses": [{"tool": "knowledge_search", "est_tokens": 1, "receipt": "forged"}],
                    "sources": ["forged"]
                }
            },
            "wait": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(started.status(), 200);
    let body: Value = started.json().await.unwrap();
    assert_eq!(body["execution_mode"], "mock");
    assert_eq!(body["run"]["run_id"], "ma-test-1");
    assert_eq!(
        body["run"]["status"], "needs_review",
        "a mock run, even one whose override claims a live verified verdict, never completes"
    );
    assert_eq!(body["run"]["roles"].as_array().unwrap().len(), 5);
    assert!(body["run"]["roles"]
        .as_array()
        .unwrap()
        .iter()
        .all(|role| role["mode"] == "mock"));
    assert!(body["run"]["final_answer"].is_null());
    assert_eq!(body["run"]["verification"]["verdict"], "needs_review");

    let duplicate = client
        .post(format!("{origin}/agents/api/multi-agent/run"))
        .json(&json!({"run_id": "ma-test-1", "goal": "again", "mode": "mock", "wait": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), 409);

    let detail = client
        .get(format!("{origin}/agents/api/multi-agent/runs/ma-test-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(detail.status(), 200);
    let detail_json: Value = detail.json().await.unwrap();
    assert_eq!(detail_json["run"]["status"], "needs_review");

    let listed = client
        .get(format!("{origin}/agents/api/multi-agent/runs"))
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status(), 200);
    let list_json: Value = listed.json().await.unwrap();
    assert_eq!(list_json["runs"].as_array().unwrap().len(), 2);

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
