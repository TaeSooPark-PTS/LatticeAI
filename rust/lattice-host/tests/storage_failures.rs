#[path = "common/product_controls.rs"]
mod product_controls;

use std::path::Path;

use axum::http::{Method, StatusCode};
use axum::Router;
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::gateway::product::product_router;
use serde_json::{json, Value};

use product_controls::{product, request};

const ADMIN: &str = "admin@storage.test";

struct Install {
    dir: tempfile::TempDir,
    state: OneDoorState,
    router: Router,
    token: String,
}

impl Install {
    fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (state, tokens) = product(dir.path(), &[ADMIN, "other@storage.test"]);
        let mut users = state.auth.users().load();
        let mut admin = users.get(ADMIN).unwrap().clone();
        admin.insert("role".into(), json!("admin"));
        users.insert(ADMIN, admin);
        state.auth.users().save(&users).unwrap();
        let router = product_router(&state);
        Self {
            dir,
            state,
            router,
            token: tokens[0].clone(),
        }
    }

    async fn send(&self, method: Method, route: &str, body: &Value) -> (StatusCode, Value) {
        let (status, _, reply) =
            request(&self.router, method, route, &self.token, None, body.clone()).await;
        (status, reply)
    }

    /// Sends the same change while `file` cannot be replaced and then again when it can.
    async fn refused_then_kept(&self, file: &str, method: Method, route: &str, body: Value) {
        let path = self.dir.path().join(file);
        let saved = block(&path);
        let (status, reply) = self.send(method.clone(), route, &body).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{route} {reply}");
        assert!(
            reply["detail"].as_str().unwrap().contains("save"),
            "{route} {reply}"
        );
        unblock(&path, saved);
        let (status, reply) = self.send(method, route, &body).await;
        assert!(status.is_success(), "{route} {status} {reply}");
    }
}

/// Puts a directory where a file is saved, which makes every attempt to replace the file fail.
fn block(path: &Path) -> Option<Vec<u8>> {
    let saved = std::fs::read(path).ok();
    if saved.is_some() {
        std::fs::remove_file(path).unwrap();
    }
    std::fs::create_dir_all(path.join("in-the-way")).unwrap();
    saved
}

fn unblock(path: &Path, saved: Option<Vec<u8>>) {
    std::fs::remove_dir_all(path).unwrap();
    if let Some(saved) = saved {
        std::fs::write(path, saved).unwrap();
    }
}

#[tokio::test]
async fn invitations_hooks_agents_and_mcp_servers_need_a_successful_save() {
    let install = Install::open();
    for (file, route, body) in [
        (
            "invitations.json",
            "/invitations",
            json!({"email": "new@storage.test"}),
        ),
        (
            "hooks.json",
            "/api/hooks/register",
            json!({"name": "note", "kind": "pre_run"}),
        ),
        (
            "agent_registry.json",
            "/agents/api/registry",
            json!({"name": "Helper"}),
        ),
        (
            "custom_mcps.json",
            "/mcp/custom",
            json!({"name": "Notes", "package": "notes-mcp"}),
        ),
    ] {
        install
            .refused_then_kept(file, Method::POST, route, body)
            .await;
    }
}

#[tokio::test]
async fn damaged_settings_are_refused_and_left_as_they_are() {
    let install = Install::open();
    for (file, route, body) in [
        (
            "hooks.json",
            "/api/hooks/register",
            json!({"name": "note", "kind": "pre_run"}),
        ),
        (
            "agent_registry.json",
            "/agents/api/registry",
            json!({"name": "Helper"}),
        ),
        (
            "custom_mcps.json",
            "/mcp/custom",
            json!({"name": "Notes", "package": "notes-mcp"}),
        ),
        (
            "invitations.json",
            "/invitations",
            json!({"email": "new@storage.test"}),
        ),
    ] {
        let path = install.dir.path().join(file);
        std::fs::write(&path, "{").unwrap();
        let (status, reply) = install.send(Method::POST, route, &body).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{route} {reply}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{", "{file}");
    }
}

#[tokio::test]
async fn workspace_changes_need_a_successful_save() {
    let install = Install::open();
    for (route, body) in [
        (
            "/workflows/api/definitions",
            json!({"name": "Plan", "nodes": [
                {"id": "trigger", "type": "trigger", "config": {"trigger": "manual"}, "next": "out"},
                {"id": "out", "type": "output", "config": {"value": "done"}},
            ]}),
        ),
        ("/automation/reviews", json!({"title": "Look at this"})),
        ("/workspace/snapshots", json!({"name": "Before"})),
        ("/plugins/disable", json!({"plugin_id": "notes"})),
        ("/agents/api/memory/snapshots", json!({"label": "Before"})),
    ] {
        install
            .refused_then_kept("workspace_os.json", Method::POST, route, body)
            .await;
    }
}

#[tokio::test]
async fn a_refused_review_leaves_nothing_behind() {
    let install = Install::open();
    let path = install.dir.path().join("workspace_os.json");
    let saved = block(&path);
    let body = json!({"title": "Only once"});
    let (status, _) = install
        .send(Method::POST, "/automation/reviews", &body)
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    unblock(&path, saved);
    let (_, listed) = install
        .send(Method::GET, "/automation/reviews", &json!({}))
        .await;
    assert!(!listed.to_string().contains("Only once"), "{listed}");
}

#[tokio::test]
async fn projects_need_a_successful_save() {
    let install = Install::open();
    let root = install.dir.path().join("project_sessions");
    if root.exists() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    std::fs::write(&root, "in the way").unwrap();
    let body = json!({"title": "Plan"});
    let (status, reply) = install.send(Method::POST, "/api/projects", &body).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{reply}");
    std::fs::remove_file(&root).unwrap();
    let (status, _) = install.send(Method::POST, "/api/projects", &body).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn account_changes_need_a_successful_save() {
    let install = Install::open();
    install
        .refused_then_kept(
            "users.json",
            Method::PATCH,
            "/account/profile",
            json!({"name": "New name"}),
        )
        .await;
    install
        .refused_then_kept(
            "users.json",
            Method::POST,
            "/setup/set-api-key",
            json!({"provider": "openai", "key": "test-value"}),
        )
        .await;
    install
        .refused_then_kept(
            "users.json",
            Method::PATCH,
            "/admin/users/other@storage.test",
            json!({"disabled": true}),
        )
        .await;
    let users = install.state.auth.users().load();
    let admin = users.get(ADMIN).unwrap();
    assert_eq!(admin["name"], "New name");
    assert_eq!(admin["api_keys"]["openai"], "test-value");
}

#[tokio::test]
async fn history_that_cannot_be_deleted_is_not_reported_as_cleared() {
    let install = Install::open();
    let db = install.dir.path().join("knowledge_graph.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "INSERT INTO conversation_messages
             (message_hash, conversation_id, workspace_id, user_email, role, content, timestamp)
             VALUES ('h1', 'c1', 'personal', 'admin@storage.test', 'user', 'hello', '2026-01-01');
         CREATE TRIGGER keep_messages BEFORE DELETE ON conversation_messages
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .unwrap();
    for route in ["/history", "/history/conversations/c1"] {
        let (status, reply) = install.send(Method::DELETE, route, &json!({})).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{route} {reply}");
    }
    let tool = "/tools/clear_history";
    let (status, reply) = install.send(Method::POST, tool, &json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{tool} {reply}");
    conn.execute_batch("DROP TRIGGER keep_messages").unwrap();
    let (status, _) = install
        .send(Method::DELETE, "/history/conversations/c1", &json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn the_history_tool_answers_with_what_it_really_deleted() {
    let install = Install::open();
    let conn =
        rusqlite::Connection::open(install.dir.path().join("knowledge_graph.sqlite")).unwrap();
    for (at, who) in [ADMIN, ADMIN, ADMIN, "other@storage.test"]
        .iter()
        .enumerate()
    {
        conn.execute(
            "INSERT INTO conversation_messages
                 (message_hash, conversation_id, workspace_id, user_email, role, content, timestamp)
                 VALUES (?1, 'c1', ?2, ?3, 'user', ?1, '2026-01-01')",
            rusqlite::params![format!("m{at}"), "personal", who],
        )
        .unwrap();
    }
    let left = || -> Vec<String> {
        let mut rows = conn
            .prepare("SELECT content FROM conversation_messages ORDER BY id")
            .unwrap();
        let found = rows.query_map([], |row| row.get(0)).unwrap();
        found.map(Result::unwrap).collect()
    };
    let tool = "/tools/clear_history";
    for unclear in [json!({"keep_last": "all"}), json!([])] {
        let (status, _) = install.send(Method::POST, tool, &unclear).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(left().len(), 4);

    let ask = json!({"keep_last": 1});
    let (status, reply) = install.send(Method::POST, tool, &ask).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply, json!({"status": "cleared", "removed": 2, "kept": 2}));
    assert_eq!(left(), ["m2", "m3"]);

    let mine = lattice_chat::PublicationGate::user_scope(Some(ADMIN));
    let being_written = install.state.publication.permit(&[mine]).unwrap();
    for removed in [1, 0] {
        let (_, reply) = install.send(Method::POST, tool, &json!({})).await;
        assert_eq!(reply["removed"], removed);
    }
    assert_eq!(left(), ["m3"], "the messages of others stay");
    assert!(
        being_written.check().is_err(),
        "an answer still being written must not come back"
    );
}
