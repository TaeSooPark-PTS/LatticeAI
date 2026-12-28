use std::collections::HashMap;
use std::time::{Duration, Instant};

use axum::Router;
use lattice_agent::tools::sandbox::Workspace;
use lattice_auth::audit::{append_audit_event, audit_log_path};
use lattice_auth::{AuthConfig, AuthState};
use lattice_platform::{adminops::admin::router as admin_router, adminops::admin::AdminState};
use lattice_platform_agent::governance::workflow_designer::{
    router as workflow_router, WorkflowDesignerState,
};
use lattice_platform_agent::toolsurface::tools::{router as tools_router, ToolsState};
use rusqlite::Connection;
use serde_json::{json, Map, Value};
use tokio::net::TcpListener;

#[tokio::test]
async fn audit_events_persist_to_sqlite_and_export_as_siem_ndjson() {
    let dir = tempfile::tempdir().unwrap();
    let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), None));

    let mut payload = Map::new();
    payload.insert("user_email".into(), json!("owner@lattice.test"));
    payload.insert("workspace_id".into(), json!("personal"));
    payload.insert("token".into(), json!("sk-topsecretvalue123456"));
    append_audit_event(&audit_log_path(dir.path()), "user_login", payload);

    let sqlite_file = dir.path().join("audit_events.sqlite");
    assert!(sqlite_file.exists(), "audit_events.sqlite created");
    let conn = Connection::open(&sqlite_file).unwrap();
    let stored = || -> i64 {
        conn.query_row("SELECT COUNT(*) FROM audit_events", [], |row| row.get(0))
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while stored() == 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(stored(), 1, "a queued low-risk event reaches the store");

    let state = AdminState::new(auth, dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, admin_router(state)).await;
    });
    let origin = format!("http://{addr}");
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .unwrap();

    let json_resp = client
        .get(format!("{origin}/admin/enterprise/siem-export"))
        .send()
        .await
        .unwrap();
    assert_eq!(json_resp.status(), 200);
    let siem: Value = json_resp.json().await.unwrap();
    assert_eq!(siem["enabled"], true);
    assert_eq!(siem["format"], "ltcai.siem.v1");
    assert_eq!(siem["count"], 1);
    assert_eq!(siem["envelope"]["records"][0]["act"], "user_login");

    let ndjson_resp = client
        .get(format!(
            "{origin}/admin/enterprise/siem-export?format=ndjson"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(ndjson_resp.status(), 200);
    let ctype = ndjson_resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(ctype.contains("application/x-ndjson"), "{ctype}");
    let lines = ndjson_resp.text().await.unwrap();
    assert!(lines.contains("\"user_login\""));
    assert!(!lines.contains("sk-topsecretvalue123456"));

    handle.abort();
}

#[tokio::test]
async fn create_document_tools_render_all_four_formats_natively_without_worker() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path().join("ws"))
        .unwrap()
        .with_confined(true);
    let brain = dir.path().join("brain");
    std::fs::create_dir_all(&brain).unwrap();
    let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), None));
    let state = ToolsState::new(auth, ws.clone(), &brain);
    assert!(state.worker.is_none());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, tools_router(state)).await;
    });
    let origin = format!("http://{addr}");
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .unwrap();

    let cleared = client
        .post(format!("{origin}/tools/clear_history"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(cleared.status(), 503, "there is no chat history to delete");

    let docx = client
        .post(format!("{origin}/tools/create_docx"))
        .json(&json!({"title": "Spec", "body": "Native DOCX", "filename": "out"}))
        .send()
        .await
        .unwrap();
    assert_eq!(docx.status(), 200);
    let docx_bytes = std::fs::read(ws.root().join("out.docx")).unwrap();
    assert!(docx_bytes.starts_with(b"PK"));

    let xlsx = client
        .post(format!("{origin}/tools/create_xlsx"))
        .json(&json!({"rows": [["Name", "Score"], ["Rust", 100]], "filename": "sheet.xlsx"}))
        .send()
        .await
        .unwrap();
    assert_eq!(xlsx.status(), 200);
    assert!(std::fs::read(ws.root().join("sheet.xlsx"))
        .unwrap()
        .starts_with(b"PK"));

    let pptx = client
        .post(format!("{origin}/tools/create_pptx"))
        .json(&json!({"title": "Deck", "slides": [{"title": "Overview", "bullets": ["Fast"]}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(pptx.status(), 200);
    assert!(std::fs::read(ws.root().join("presentation.pptx"))
        .unwrap()
        .starts_with(b"PK"));

    let pdf = client
        .post(format!("{origin}/tools/create_pdf"))
        .json(&json!({"title": "Report", "body": "Native PDF body"}))
        .send()
        .await
        .unwrap();
    assert_eq!(pdf.status(), 200);
    assert!(std::fs::read(ws.root().join("document.pdf"))
        .unwrap()
        .starts_with(b"%PDF-"));

    handle.abort();
}

#[tokio::test]
async fn workflow_run_stream_serves_sse_snapshot_for_completed_run() {
    let dir = tempfile::tempdir().unwrap();
    let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), None));
    let state = WorkflowDesignerState::new(auth, dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app: Router = workflow_router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let origin = format!("http://{addr}");
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .unwrap();

    let created = client
        .post(format!("{origin}/workflows/api/definitions"))
        .json(&json!({
            "name": "Stream check",
            "nodes": [
                {"id": "n1", "type": "trigger", "name": "Manual", "config": {"trigger": "manual"}, "next": "n2"},
                {"id": "n2", "type": "output", "name": "Done", "config": {"message": "ok"}, "next": null}
            ]
        }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let wf_id = created["workflow"]["id"].as_str().unwrap();

    let run = client
        .post(format!("{origin}/workflows/api/definitions/{wf_id}/run"))
        .json(&json!({"inputs": {}}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let run_id = run["run"]["id"].as_str().unwrap();

    let sse = client
        .get(format!("{origin}/workflows/api/runs/{run_id}/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status(), 200);
    let body = sse.text().await.unwrap();
    assert!(body.contains("event: snapshot"), "{body}");
    assert!(body.contains(run_id), "{body}");

    handle.abort();
}
