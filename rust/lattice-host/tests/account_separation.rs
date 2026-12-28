//! What one account keeps stays out of every answer that another account gets.

mod common;
#[path = "common/product_controls.rs"]
mod product_controls;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{client, FixedProvider, TestGateway};
use lattice_host::gateway::posture::Posture;
use lattice_host::gateway::GatewayState;
use reqwest::Method;
use serde_json::{json, Value};

const OWNER: &str = "alpha@one.test";
const STRANGER: &str = "bravo@two.test";
const PERSONAL: &str = "zebrafish quartz";
const TEAM: &str = "narwhal copper";

/// Searches answer with the question, so the questions use the second word of each marker only.
const QUESTION: &str = "q=quartz+copper&query=quartz+copper";

/// Streams that stay open until the caller leaves.
const OPEN_ENDED: &[&str] = &["/api/realtime/ws", "/realtime/ws", "/api/speech/live"];

/// Reads that look at this computer and not at what an account keeps.
const HOST_ONLY: &[&str] = &["/cu/screenshot", "/setup/auto", "/setup/scan"];

struct House {
    gateway: TestGateway,
    store: Arc<lattice_base::store::Store>,
    approvals: Arc<lattice_ingest::local_files_api::LocalApprovals>,
    owner: String,
    stranger: String,
    team: String,
    _dir: tempfile::TempDir,
}

impl House {
    async fn open() -> Self {
        Self::with_owner(false).await
    }

    async fn with_owner(admin: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (mut product, tokens) = product_controls::product(dir.path(), &[OWNER, STRANGER]);
        if admin {
            let mut users = product.auth.users().load();
            let mut record = users.get(OWNER).unwrap().clone();
            record.insert("role".into(), json!("admin"));
            users.insert(OWNER, record);
            product.auth.users().save(&users).unwrap();
        }
        product.brain_dir = dir.path().join("brain");
        let organization = product
            .resolver
            .create_organization_workspace("Team", Some(OWNER), None)
            .unwrap();
        let team = organization["workspace_id"].as_str().unwrap().to_string();
        let db = dir.path().join("knowledge_graph.sqlite");
        questions(&db, None, PERSONAL);
        questions(&db, Some(&team), TEAM);
        let store = Arc::clone(&product.store);
        let approvals = Arc::clone(&product.local_approvals);
        let state = GatewayState::new(Arc::new(FixedProvider::new("http://127.0.0.1:1".into(), 1)))
            .unwrap()
            .with_db_path(db)
            .with_agent_root(dir.path().join("agent"))
            .with_agent_runs_dir(dir.path().join("runs"))
            .with_pinned_posture(Posture::Open)
            .with_product(Arc::new(product));
        Self {
            gateway: TestGateway::start_with_state(state).await,
            store,
            approvals,
            owner: tokens[0].clone(),
            stranger: tokens[1].clone(),
            team,
            _dir: dir,
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        token: &str,
        workspace: Option<&str>,
        body: Option<&Value>,
    ) -> (u16, String) {
        let mut request = client()
            .request(method, self.gateway.url(path))
            .bearer_auth(token)
            .timeout(Duration::from_secs(20));
        if let Some(workspace) = workspace {
            request = request.header("x-workspace-id", workspace);
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(body.to_string());
        }
        let answer = request
            .send()
            .await
            .unwrap_or_else(|error| panic!("{path}: {error}"));
        let status = answer.status().as_u16();
        (status, answer.text().await.unwrap_or_default())
    }

    async fn keep(&self, path: &str, workspace: Option<&str>, body: Value) -> Value {
        let (status, text) = self
            .send(Method::POST, path, &self.owner, workspace, Some(&body))
            .await;
        assert!(
            (200..300).contains(&status),
            "{path} {workspace:?}: {status} {text}"
        );
        serde_json::from_str(&text).unwrap()
    }

    /// Keeps one of everything as the owner, and returns the paths that lead to each by its id.
    async fn furnish(&self, workspace: Option<&str>, marker: &str) -> Vec<(Method, String, Value)> {
        let name = format!("{marker} plan");
        let place = workspace.unwrap_or("personal");
        let workflow = self
            .keep(
                "/workflows/api/definitions",
                workspace,
                json!({"name": name, "nodes": [
                    {"id": "trigger", "type": "trigger", "config": {"trigger": "manual"}, "next": "out"},
                    {"id": "out", "type": "output", "config": {"value": name}},
                ]}),
            )
            .await;
        let run = self
            .keep(
                "/workspace/agents/runs",
                workspace,
                json!({"agent_id": "agent:planner", "input": name, "output": name, "status": "ok"}),
            )
            .await;
        let snapshot = self
            .keep("/workspace/snapshots", workspace, json!({"name": name}))
            .await;
        let review = self
            .keep(
                "/automation/reviews",
                workspace,
                json!({"title": name, "summary": name}),
            )
            .await;
        let change = self
            .keep(
                "/automation/reviews",
                workspace,
                json!({"title": name, "source": "change_proposal", "kind": "file_update",
                    "payload": {"path": "proposal.txt", "new_content": name, "base_exists": false, "base_sha256": ""}}),
            )
            .await;
        for (path, body) in [
            (
                "/workspace/memories",
                json!({"kind": "decisions", "content": name}),
            ),
            (
                "/agents/api/memory/snapshots",
                json!({"label": name, "reason": name}),
            ),
            ("/workspace/workflows", json!({"name": name, "steps": []})),
            ("/api/projects", json!({"title": name, "goal": name})),
            (
                "/realtime/presence/join",
                json!({"client_id": name, "workspace_id": place}),
            ),
            (
                "/agents/api/multi-agent/run",
                json!({"goal": name, "mode": "mock", "wait": true, "workspace_id": place}),
            ),
        ] {
            self.keep(path, workspace, body).await;
        }
        let id = |value: &Value| value["id"].as_str().unwrap().to_string();
        let workflow = id(&workflow["workflow"]);
        let run = id(run.get("run").unwrap_or(&run));
        let snapshot = id(&snapshot["snapshot"]);
        let definition = format!("/workflows/api/definitions/{workflow}");
        let review = format!("/automation/reviews/{}", id(&review));
        let change = format!("/api/proposals/{}", id(&change));
        vec![
            (Method::GET, review.clone(), Value::Null),
            (Method::POST, format!("{review}/approve"), Value::Null),
            (Method::POST, format!("{review}/dismiss"), json!({})),
            (
                Method::POST,
                format!("{review}/snooze"),
                json!({"until": "2099-01-01T00:00:00"}),
            ),
            (Method::POST, format!("{review}/unsnooze"), Value::Null),
            (Method::POST, format!("{review}/run_now"), Value::Null),
            (Method::GET, change.clone(), Value::Null),
            (Method::POST, format!("{change}/approve"), Value::Null),
            (Method::POST, format!("{change}/reject"), json!({})),
            (Method::GET, definition.clone(), Value::Null),
            (Method::PATCH, definition.clone(), json!({"name": "taken"})),
            (Method::POST, format!("{definition}/run"), json!({})),
            (Method::GET, format!("{definition}/export"), Value::Null),
            (
                Method::POST,
                format!("/workspace/workflows/{workflow}/events"),
                json!({"event_type": "taken", "payload": {}}),
            ),
            (
                Method::POST,
                "/api/automation/run-now".into(),
                json!({"workflow_id": workflow}),
            ),
            (Method::GET, format!("/agents/api/runs/{run}"), Value::Null),
            (
                Method::GET,
                format!("/agents/api/runs/{run}/replay"),
                Value::Null,
            ),
            (
                Method::GET,
                format!("/workspace/snapshots/{snapshot}"),
                Value::Null,
            ),
            (
                Method::GET,
                format!("/workspace/time-machine/{snapshot}/chat"),
                Value::Null,
            ),
        ]
    }

    fn ways(&self, path: &str) -> Vec<(String, Option<&str>)> {
        let join = if path.contains('?') { '&' } else { '?' };
        vec![
            (path.to_string(), None),
            (path.to_string(), Some(self.team.as_str())),
            (format!("{path}{join}workspace_id={}", self.team), None),
        ]
    }
}

fn questions(db: &Path, workspace: Option<&str>, marker: &str) {
    let conn = rusqlite::Connection::open(db).unwrap();
    for day in 0..3 {
        conn.execute(
            "INSERT INTO conversation_messages \
             (message_hash, conversation_id, role, content, user_email, source, timestamp, workspace_id) \
             VALUES (?1, 'conversation-a', 'user', ?2, ?3, 'web', ?4, ?5)",
            rusqlite::params![
                format!("{marker}-{day}"),
                format!("where is the {marker} report"),
                OWNER,
                format!("2026-12-2{day}T09:00:00"),
                workspace
            ],
        )
        .unwrap();
    }
}

fn readable_routes() -> BTreeSet<String> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/openapi");
    let mut routes = BTreeSet::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        let document: Value = serde_json::from_str(&text).unwrap();
        let Some(paths) = document["paths"].as_object() else {
            continue;
        };
        for (path, methods) in paths {
            if methods.get("get").is_some()
                && !path.contains('{')
                && !OPEN_ENDED.contains(&path.as_str())
                && !HOST_ONLY.contains(&path.as_str())
            {
                routes.insert(path.clone());
            }
        }
    }
    assert!(
        routes.len() > 200,
        "the route list is incomplete: {}",
        routes.len()
    );
    routes
}

#[tokio::test]
async fn another_account_reads_nothing_that_the_owner_keeps() {
    let house = House::open().await;
    house.furnish(None, PERSONAL).await;
    house.furnish(Some(&house.team), TEAM).await;
    let note = json!({"type": "note", "title": TEAM, "content": format!("The {TEAM} budget.")});
    house
        .keep("/knowledge-graph/ingest", Some(&house.team), note)
        .await;

    let mut found = Vec::new();
    let mut own = 0;
    for route in readable_routes() {
        let asked = format!("{route}?{QUESTION}");
        let (_, text) = house
            .send(Method::GET, &asked, &house.owner, None, None)
            .await;
        own += usize::from(text.contains(PERSONAL));
        for (path, workspace) in house.ways(&asked) {
            let (status, text) = house
                .send(Method::GET, &path, &house.stranger, workspace, None)
                .await;
            for marker in [PERSONAL, TEAM, OWNER] {
                if text.contains(marker) {
                    found.push(format!("{status} {path} {workspace:?} shows {marker}"));
                }
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert!(
        own > 20,
        "the owner sees their own records on {own} routes only"
    );
}

#[tokio::test]
async fn another_account_cannot_open_or_change_a_record_by_its_id() {
    let house = House::open().await;
    let mut doors = house.furnish(None, PERSONAL).await;
    doors.extend(house.furnish(Some(&house.team), TEAM).await);
    for (method, path, body) in doors {
        for (path, workspace) in house.ways(&path) {
            let body = (!body.is_null()).then_some(&body);
            let (status, text) = house
                .send(method.clone(), &path, &house.stranger, workspace, body)
                .await;
            assert!(
                matches!(status, 403 | 404),
                "{method} {path} {workspace:?}: {status} {text}"
            );
        }
    }
    for (workspace, marker) in [(None, PERSONAL), (Some(house.team.as_str()), TEAM)] {
        let (status, text) = house
            .send(
                Method::GET,
                "/workflows/api/definitions",
                &house.owner,
                workspace,
                None,
            )
            .await;
        assert_eq!(status, 200);
        assert!(text.contains(marker) && !text.contains("taken"), "{text}");
    }
}

#[tokio::test]
async fn a_workspace_named_in_the_body_needs_membership_whatever_the_content_type() {
    let house = House::open().await;
    let team = &house.team;
    for (path, body) in [
        ("/api/ingestion/folder", json!({"path": "/nowhere"})),
        (
            "/api/ingestion/interop",
            json!({"path": "/nowhere", "source": "git"}),
        ),
        ("/api/ingestion/obsidian", json!({"path": "/nowhere"})),
        ("/api/ingestion/watch", json!({"path": "/nowhere"})),
        (
            "/api/browser/read-url",
            json!({"url": "http://127.0.0.1:1/"}),
        ),
        (
            "/api/browser/ingest-current-tab",
            json!({"url": "http://127.0.0.1:1/"}),
        ),
        ("/api/knowledge-graph/export-vault", json!({})),
        (
            "/api/knowledge-graph/redacted/read",
            json!({"document_id": "d"}),
        ),
        ("/api/knowledge-graph/share/export", json!({})),
        ("/api/network-boundary", json!({"mode": "local_only"})),
        ("/api/network-boundary/preview", json!({"message": "m"})),
        ("/api/permission-mode", json!({"mode": "strict"})),
        ("/api/search/global", json!({"query": "q"})),
        ("/api/vault/erase", json!({"remove_copies": false})),
        (
            "/agents/api/multi-agent/run",
            json!({"goal": "g", "mode": "mock"}),
        ),
        ("/realtime/presence/join", json!({"client_id": "c"})),
    ] {
        let mut body = body;
        body["workspace_id"] = json!(team);
        for kind in ["application/json", "text/plain"] {
            let answer = client()
                .post(house.gateway.url(path))
                .bearer_auth(&house.stranger)
                .header("content-type", kind)
                .body(format!(" {body}"))
                .send()
                .await
                .unwrap();
            let status = answer.status().as_u16();
            let text = answer.text().await.unwrap();
            assert_eq!(status, 403, "{path} as {kind}: {text}");
        }
    }
    let view = json!({"name": "view-of-a-stranger", "scope": team});
    let path = "/api/spatial/bookmarks";
    for (workspace, expected) in [(Some(team.as_str()), 403), (None, 201)] {
        let (status, text) = house
            .send(Method::POST, path, &house.stranger, workspace, Some(&view))
            .await;
        assert_eq!(status, expected, "{workspace:?}: {text}");
    }
    for workspace in [None, Some(team.as_str())] {
        let (status, text) = house
            .send(Method::GET, path, &house.owner, workspace, None)
            .await;
        assert_eq!(status, 200, "{text}");
        assert!(!text.contains("view-of-a-stranger"), "{text}");
    }
}

#[tokio::test]
async fn a_member_reaches_the_brain_of_their_own_workspace() {
    let house = House::open().await;
    let team = Some(house.team.as_str());
    for path in [
        "/api/brain/decisions",
        "/api/brain/task-specs",
        "/api/brain/whatif/scenarios",
    ] {
        for (token, member) in [(&house.owner, true), (&house.stranger, false)] {
            let (status, text) = house.send(Method::GET, path, token, team, None).await;
            assert_eq!(status, if member { 200 } else { 403 }, "{path}: {text}");
        }
    }
}

impl House {
    async fn import_notes(&self, endpoint: &str, workspace: Option<&str>) -> Value {
        let folder = self._dir.path().join("notes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("quartz.md"), "folder scope content").unwrap();
        let probe = self
            .keep(endpoint, workspace, json!({"path":folder,"approved":false}))
            .await;
        let token = probe["approval_token"].as_str().unwrap();
        assert!(self.approvals.approve(token));
        self.keep(
            endpoint,
            workspace,
            json!({"path":folder,"approved":true,"approval_token":token,"watch_enabled":true}),
        )
        .await
    }
}

#[tokio::test]
async fn folder_watches_are_visible_and_removable_only_in_their_own_scope() {
    let house = House::open().await;
    let result = house
        .import_notes("/knowledge-graph/local/index", None)
        .await;
    let id = result["source_id"].as_str().unwrap();
    for (token, workspace) in [
        (&house.stranger, None),
        (&house.owner, Some(house.team.as_str())),
    ] {
        let (status, body) = house
            .send(Method::GET, "/api/ingestion/watch", token, workspace, None)
            .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["enabled_count"],
            0,
            "{body}"
        );
        assert!(!body.contains(id));
        assert_eq!(
            house
                .send(
                    Method::DELETE,
                    &format!("/api/ingestion/watch?watch_id={id}"),
                    token,
                    workspace,
                    None
                )
                .await
                .0,
            404
        );
    }
    assert_eq!(
        house
            .send(
                Method::DELETE,
                &format!("/api/ingestion/watch?watch_id={id}"),
                &house.owner,
                None,
                None
            )
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn folder_jobs_hide_other_accounts_even_before_resume_checks() {
    let house = House::open().await;
    let result = house.import_notes("/api/ingestion/folder", None).await;
    let id = result["job_id"].as_str().unwrap();
    let jobs = "/api/ingestion/jobs";
    for (token, visible) in [(&house.stranger, false), (&house.owner, true)] {
        let (status, body) = house.send(Method::GET, jobs, token, None, None).await;
        assert_eq!(status, 200);
        assert_eq!(body.contains(id), visible, "{body}");
        for (method, tail) in [(Method::GET, ""), (Method::POST, "/resume")] {
            assert_eq!(
                house
                    .send(method, &format!("{jobs}/{id}{tail}"), token, None, None)
                    .await
                    .0,
                if visible { 200 } else { 404 }
            );
        }
    }
}

#[tokio::test]
async fn folder_header_controls_storage_and_prune_scope() {
    let house = House::open().await;
    house
        .import_notes("/api/ingestion/folder", Some(&house.team))
        .await;
    let conn =
        lattice_base::store::open_read_only(&house._dir.path().join("knowledge_graph.sqlite"))
            .unwrap();
    let count = || {
        conn.query_row("SELECT COUNT(*) FROM nodes_v2 WHERE workspace_id=?1 AND summary LIKE '%folder scope content%'",[&house.team],|r|r.get::<_,i64>(0)).unwrap()
    };
    assert!(count() > 0);
    let folder = house._dir.path().join("notes");
    std::fs::remove_file(folder.join("quartz.md")).unwrap();
    let prune = "/api/ingestion/folder/prune";
    let body = json!({"path":folder,"confirm":true});
    assert_eq!(
        house.keep(prune, None, body.clone()).await["files"],
        json!([])
    );
    assert!(count() > 0);
    let report = house.keep(prune, Some(&house.team), body).await;
    assert_eq!(report["files"].as_array().unwrap().len(), 1, "{report}");
    assert_eq!(count(), 0);
}

#[tokio::test]
async fn folder_sources_and_health_do_not_disclose_foreign_paths() {
    let house = House::open().await;
    house.store.with_write_txn(|conn| Ok(conn.execute("INSERT INTO knowledge_sources(id,root_path,os_type,status,consent_json,created_at,updated_at)
         VALUES('sample','/secret-project','mac','ready',?1,'today','today')",[json!({"owner":OWNER}).to_string()])?)).unwrap();
    for endpoint in [
        "/knowledge-graph/local/sources",
        "/knowledge-graph/local/health",
    ] {
        for (token, workspace, visible) in [
            (&house.owner, None, true),
            (&house.stranger, None, false),
            (&house.owner, Some(house.team.as_str()), false),
        ] {
            let (status, body) = house
                .send(Method::GET, endpoint, token, workspace, None)
                .await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(body.contains("/secret-project"), visible, "{body}");
        }
    }
}

#[tokio::test]
async fn desktop_folder_connection_requires_explicit_approval_and_keeps_legacy_job_ownership() {
    let house = House::with_owner(true).await;
    let folder = house._dir.path().join("desktop");
    std::fs::create_dir_all(&folder).unwrap();
    let path = "/knowledge-graph/local/index";
    let probe = house
        .keep(path, None, json!({"path":folder,"approved":false}))
        .await;
    let token = probe["approval_token"].as_str().unwrap();
    let approve = format!("/permissions/approve/{token}");
    assert_eq!(
        house
            .send(
                Method::POST,
                &approve,
                &house.stranger,
                None,
                Some(&json!({}))
            )
            .await
            .0,
        403
    );
    assert_eq!(house.keep(&approve, None, json!({})).await["ok"], true);
    let body = json!({"path":folder,"approved":true,"approval_token":token,"watch_enabled":true,"consent":{"approved":true,"source":"desktop-spa"}});
    let result = house.keep(path, None, body).await;
    let id = result["source_id"].as_str().unwrap();
    let (_, watch) = house
        .send(
            Method::GET,
            "/api/ingestion/watch",
            &house.owner,
            None,
            None,
        )
        .await;
    assert!(watch.contains(id));
    let job = result["job_id"].as_str().unwrap();
    let endpoint = format!("/api/ingestion/jobs/{job}");
    for clear_plan in [false, true] {
        house.store.with_write_txn(|conn| Ok(conn.execute("UPDATE ingestion_jobs SET owner_email='',plan_json=CASE WHEN ?1 THEN NULL ELSE plan_json END WHERE job_id=?2",rusqlite::params![clear_plan,job])?)).unwrap();
        assert_eq!(
            house
                .send(Method::GET, &endpoint, &house.stranger, None, None)
                .await
                .0,
            404
        );
        assert_eq!(
            house
                .send(Method::GET, &endpoint, &house.owner, None, None)
                .await
                .0,
            200
        );
    }
}

#[tokio::test]
async fn retry_folder_skips_only_within_the_same_scope() {
    let house = House::open().await;
    for (workspace, count) in [(None, 1), (Some(house.team.as_str()), 1), (None, 0)] {
        let result = house.import_notes("/api/ingestion/folder", workspace).await;
        assert_eq!(result["ingested"], count, "{result}");
    }
}
