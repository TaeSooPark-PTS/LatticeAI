//! Every step of a run that changes something is proven in the audit chain before and after it
//! runs, and a step that cannot be proven does not run.

#[path = "common/product_controls.rs"]
mod product_controls;
#[path = "common/turns.rs"]
mod turns;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use lattice_agent::tools::sandbox::{resolve_isolated_agent_root, IsolatedRootSpec};
use lattice_auth::step_proof::{check, digest};
use lattice_host::gateway::agent_bind::{bind_agent_run, AgentBindState};
use lattice_host::gateway::product::product_router;
use rusqlite::Connection;
use serde_json::{json, Value};

use product_controls::{product, product_with_worker, request};

const EMAILS: &[&str] = &["owner@lattice.test", "other@lattice.test"];
const ASKED: &str = "회의록.md를 쓰고 할 일을 할일.md에 정리한 다음 담당자를 고쳐줘";

async fn model(answers: Vec<Value>) -> String {
    let asked = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/agent/llm",
        post(move |_: Json<Value>| {
            let turn = asked.fetch_add(1, Ordering::SeqCst).min(answers.len() - 1);
            let text = answers[turn].to_string();
            async move { Json(json!({ "text": text })) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

fn answers() -> Vec<Value> {
    vec![
        json!({"action": "plan", "goal": "회의 정리", "steps": [
            {"action": "write_file", "args": {"path": "회의록.md"}},
            {"action": "write_file", "args": {"path": "할일.md"}},
            {"action": "read_file", "args": {"path": "회의록.md"}},
            {"action": "edit_file", "args": {"path": "할일.md"}}]}),
        json!({"action": "write_file", "args":
            {"path": "회의록.md", "content": "# 회의록\n\n가격을 올리기로 했습니다.\n"}}),
        json!({"action": "write_file", "args":
            {"path": "할일.md", "content": "# 할 일\n\n- 가격표 고치기: 민수\n"}}),
        json!({"action": "read_file", "args": {"path": "회의록.md"}}),
        json!({"action": "todo_write", "args": {"todos": [
            {"content": "가격표 고치기", "status": "pending"}]}}),
        json!({"action": "final", "message": "회의록과 할 일을 정리했습니다."}),
        json!({"action": "verdict", "verdict": "PASS", "next_state": "DONE",
            "reason": "확인했습니다", "corrections": []}),
    ]
}

struct App {
    dir: PathBuf,
    router: Router,
    tokens: Vec<String>,
}

impl App {
    async fn open(dir: &Path) -> Self {
        let origin = model(answers()).await;
        let (state, tokens) = product_with_worker(dir, EMAILS, &origin);
        let bind = AgentBindState::from_product(&state);
        Self {
            dir: dir.to_path_buf(),
            router: product_router(&state)
                .layer(axum::middleware::from_fn_with_state(bind, bind_agent_run)),
            tokens,
        }
    }

    async fn call(&self, who: usize, method: Method, path: &str, body: Value) -> (u16, Value) {
        let (status, _, value) =
            request(&self.router, method, path, &self.tokens[who], None, body).await;
        (status.as_u16(), value)
    }

    async fn ask(&self) -> Value {
        let body = json!({"message": ASKED, "language_hint": "Korean", "max_steps": 20,
            "permission_mode": "trusted", "agent_profile": "standard", "probe_profile": false});
        let (_, first) = self.call(0, Method::POST, "/agent", body).await;
        let Some(token) = first["approval"]["token"].as_str() else {
            return first;
        };
        let body = json!({"run_id": first["run_id"], "approval_token": token, "approved": true});
        self.call(0, Method::POST, "/agent/resume", body).await.1
    }

    async fn proof(&self, who: usize, run: &str) -> (u16, Value) {
        let path = format!("/api/agent/changes/{run}/proof");
        self.call(who, Method::GET, &path, json!({})).await
    }

    fn root(&self) -> PathBuf {
        resolve_isolated_agent_root(&IsolatedRootSpec {
            base_root: self.dir.join("agent"),
            user_id: Some(EMAILS[0].into()),
            tenant_id: None,
            workspace_id: None,
            shared_authorized: false,
            require_user_isolation: true,
        })
        .unwrap()
    }

    /// Makes the audit store refuse every event of this kind.
    fn refuse(&self, event: &str) {
        let store = lattice_auth::audit_sqlite::sqlite_path(&self.dir);
        lattice_auth::audit_sqlite::store_for(&self.dir).unwrap();
        Connection::open(store)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER refuse BEFORE INSERT ON audit_events
                 WHEN NEW.action = '{event}' BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
            ))
            .unwrap();
    }
}

fn hash_of(path: &Path) -> Value {
    let bytes = std::fs::read(path).unwrap();
    json!(lattice_base::runtime::sha256_text(
        std::str::from_utf8(&bytes).unwrap()
    ))
}

#[tokio::test]
async fn every_changing_step_of_a_run_is_proven_and_links_to_the_next() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let app = App::open(dir.path()).await;
    let done = app.ask().await;
    assert_eq!(done["final_state"], "DONE", "{done}");
    let run = done["proof"]["run_id"].as_str().unwrap();
    let (status, seen) = app.proof(0, run).await;
    assert_eq!(status, 200, "{seen}");
    assert_eq!(app.proof(1, run).await.0, 404);

    let proofs: Vec<Value> = seen["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["proof"].clone())
        .collect();
    let report = check(run, &proofs);
    assert!(report.is_whole(), "{seen}");
    assert_eq!(
        (&seen["intact"], &seen["complete"]),
        (&json!(true), &json!(true))
    );

    let changing: Vec<&Value> = done["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step.get("result").is_some() && step["risk"] != "low")
        .collect();
    let started: Vec<&Value> = proofs.iter().filter(|p| p["phase"] == "before").collect();
    assert_eq!(started.len(), 3, "{seen}");
    assert_eq!(done["proof"]["steps"], 3);
    let tools = |steps: &[&Value], at: &str| -> Vec<Value> {
        steps
            .iter()
            .map(|s| s.pointer(at).unwrap().clone())
            .collect()
    };
    assert_eq!(tools(&changing, "/action"), tools(&started, "/step/tool"));

    let steps = done["steps"].as_array().unwrap();
    for proof in &started {
        let step = &proof["step"];
        assert_eq!(step["tier"], "A3");
        assert_eq!(step["policy"]["risk"], "write");
        assert!(!step["approval"].as_str().unwrap().is_empty());
        let evidence = (0..=steps.len())
            .map(|upto| digest(&json!({"request": ASKED, "steps": steps[..upto]})))
            .any(|hash| step["evidence_hash"] == json!(hash));
        assert!(evidence, "the evidence is what the run returned");
    }
    let note = app.root().join("회의록.md");
    assert_eq!(started[0]["step"]["before"]["state"], "absent");
    assert_eq!(proofs[1]["step"]["after"]["subject"], "회의록.md");
    assert_eq!(proofs[1]["step"]["after"]["state"], hash_of(&note));
    assert_eq!(proofs[1]["step"]["holds"], true);

    let store = lattice_auth::audit_sqlite::sqlite_path(dir.path());
    Connection::open(store)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER audit_events_no_delete;
             DELETE FROM audit_events WHERE action = 'agent_step_end';",
        )
        .unwrap();
    assert_eq!(app.proof(0, run).await.1["intact"], false);
}

#[tokio::test]
async fn a_step_that_cannot_be_proven_does_not_run() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let app = App::open(dir.path()).await;
    app.refuse("agent_tool_call");
    let done = app.ask().await;
    assert_ne!(done["final_state"], "DONE", "{done}");
    assert!(done.get("proof").is_none(), "{done}");
    for file in ["회의록.md", "할일.md"] {
        assert!(!app.root().join(file).exists(), "{file}");
    }
}

#[tokio::test]
async fn after_a_step_whose_end_is_not_recorded_nothing_more_is_changed() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let app = App::open(dir.path()).await;
    app.refuse("agent_step_end");
    let done = app.ask().await;
    assert_eq!(done["final_state"], "NEEDS_REVIEW", "{done}");
    assert!(done["response"].as_str().unwrap().contains("감사 기록"));
    assert_eq!(done["proof"]["steps"], 1, "{done}");
    assert!(!app.root().join("할일.md").exists());
    let run = done["proof"]["run_id"].as_str().unwrap();
    let (_, seen) = app.proof(0, run).await;
    assert_eq!(
        (&seen["complete"], &seen["unfinished"]),
        (&json!(false), &json!(1))
    );
}

#[tokio::test]
async fn a_workflow_keeps_one_chain_across_the_wait_for_approval() {
    let _turn = turns::take().await;
    let dir = tempfile::tempdir().unwrap();
    let (state, tokens) = product(dir.path(), EMAILS);
    let router = product_router(&state);
    let call = |method, path: String, body| {
        let (router, token) = (router.clone(), tokens[0].clone());
        async move { request(&router, method, &path, &token, None, body).await }
    };
    let definition = json!({"name": "주간 정리", "nodes": [
        {"id": "start", "type": "trigger", "config": {"trigger": "manual"}, "next": "tell"},
        {"id": "tell", "type": "output", "config": {"value": "정리를 시작합니다", "review_queue": true}, "next": "ask"},
        {"id": "ask", "type": "output", "config":
            {"value": "정리를 마쳤습니다", "review_queue": true, "requires_approval": true}},
    ]});
    let (status, _, made) = call(
        Method::POST,
        "/workflows/api/definitions".into(),
        definition,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let path = format!(
        "/workflows/api/definitions/{}/run",
        made["workflow"]["id"].as_str().unwrap()
    );
    let (_, _, started) = call(Method::POST, path, json!({"inputs": {}})).await;
    let id = started["run"]["id"].as_str().unwrap();
    let base = format!("/workflows/api/runs/{id}");
    let (status, _, waiting) = call(Method::GET, format!("{base}/proof"), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{waiting}");
    assert_eq!(waiting["steps"], 1, "{waiting}");

    let approve = format!("{base}/steps/ask/approve");
    let (_, _, challenge) = call(Method::POST, approve.clone(), json!({})).await;
    let token = json!({"approval_token": challenge["approval_token"]});
    let (status, _, approved) = call(Method::POST, approve, token).await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let (_, _, seen) = call(Method::GET, format!("{base}/proof"), json!({})).await;
    assert_eq!(
        (&seen["steps"], &seen["complete"]),
        (&json!(2), &json!(true)),
        "{seen}"
    );
    assert_eq!(seen["intact"], true);
    let approvals: Vec<&Value> = seen["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|record| record["proof"]["step"].get("approval"))
        .collect();
    assert_eq!(approvals, ["started_workflow", "person"]);
    let stranger = request(
        &router,
        Method::GET,
        &format!("{base}/proof"),
        &tokens[1],
        None,
        json!({}),
    )
    .await;
    assert_eq!(stranger.0, StatusCode::NOT_FOUND);
}
