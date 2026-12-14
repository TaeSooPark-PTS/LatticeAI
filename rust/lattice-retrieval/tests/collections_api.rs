use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use lattice_auth::{AuthConfig, AuthState};
use lattice_base::store::{restore_database, RuntimeConfig, Store};
use lattice_knowledge::graph_write::types::IngestContentRequest;
use lattice_knowledge::graph_write::{schema, GraphWriter};
use lattice_retrieval::search_api::{AllowedScopes, RetrievalApiState};
use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};

const ALICE: &str = "alice@collections.test";
const BOB: &str = "bob@collections.test";

#[derive(Default)]
struct Scopes(Mutex<BTreeSet<String>>);

impl AllowedScopes for Scopes {
    fn allowed_scopes(&self, _: &str) -> BTreeSet<String> {
        self.0.lock().unwrap().clone()
    }
}

struct Install {
    dir: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
    origin: String,
    client: Client,
    token: String,
    other: String,
    graph: GraphWriter,
    scopes: Arc<Scopes>,
}

impl Drop for Install {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Install {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runtime = RuntimeConfig::resolve(dir.path().to_str(), None, None, None);
        let store = Arc::new(Store::open(&runtime.graph_db_path()).unwrap());
        let graph = GraphWriter::open(store.clone(), dir.path().join("blobs")).unwrap();
        let env = HashMap::from([("LATTICEAI_REQUIRE_AUTH".into(), "1".into())]);
        let mut config = AuthConfig::from_map(&env, None);
        config.data_dir = dir.path().to_owned();
        let auth = AuthState::new(config);
        let mut users = lattice_auth::Users::new();
        for email in [ALICE, BOB] {
            users.insert(email, json!({"email": email, "id": lattice_auth::stable_user_id(email), "role": "user", "disabled": false}).as_object().unwrap().clone());
        }
        auth.users().save(&users);
        let token = auth
            .sessions()
            .create(&lattice_auth::stable_user_id(ALICE), Some(ALICE));
        let other = auth
            .sessions()
            .create(&lattice_auth::stable_user_id(BOB), Some(BOB));
        let scopes = Arc::new(Scopes(Mutex::new(BTreeSet::from([
            "personal".into(),
            "team".into(),
        ]))));
        let state = Arc::new(
            RetrievalApiState::new(auth, Some(store), runtime)
                .with_graph(graph.clone())
                .with_scopes(scopes.clone()),
        );
        let router = lattice_retrieval::collections_api::router(state.clone())
            .merge(lattice_retrieval::knowledge_graph_api::router(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            dir,
            server,
            origin,
            client: Client::new(),
            token,
            other,
            graph,
            scopes,
        }
    }

    async fn call(
        &self,
        method: Method,
        relative: &str,
        workspace: &str,
        token: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let request = self
            .client
            .request(method, format!("{}{relative}", self.origin))
            .bearer_auth(token)
            .header("x-workspace-id", workspace)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        let status = request.status();
        (
            status,
            serde_json::from_str(&request.text().await.unwrap()).unwrap(),
        )
    }

    async fn collection(&self, method: Method, suffix: &str, body: Value) -> (StatusCode, Value) {
        self.call(
            method,
            &format!("/api/collections{suffix}"),
            "personal",
            &self.token,
            body,
        )
        .await
    }

    fn add_note(&self, title: &str, owner: &str, workspace: &str, visibility: &str) -> String {
        self.graph
            .ingest_content(&IngestContentRequest {
                source_type: "note".into(),
                title: title.into(),
                text: format!("{title} obsidianfalcon launch planning"),
                owner: Some(owner.into()),
                workspace_id: Some(workspace.into()),
                visibility: Some(visibility.into()),
                ..Default::default()
            })
            .unwrap()
            .node_id
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../fixtures/http/saved_collections.json")).unwrap()
}

#[tokio::test]
async fn saved_searches_have_owner_limits_and_survive_local_snapshot_replacement() {
    let install = Arc::new(Install::start().await);
    let db = install.graph.store();
    db.with_write_txn(|txn| {
        txn.execute("DROP TABLE IF EXISTS saved_collections", [])?;
        schema::ensure_saved_collections_schema(txn)?;
        schema::ensure_saved_collections_schema(txn)
    })
    .unwrap();
    let input = fixture()["create"].clone();
    let (status, saved) = install.collection(Method::POST, "", input.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    for (key, expected) in fixture()["expected"].as_object().unwrap() {
        assert_eq!(&saved[key], expected, "{key}");
    }
    let too_long = json!({"name": "Cap", "query": "한".repeat(683)});
    assert_eq!(
        install.collection(Method::POST, "", too_long).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let id = saved["id"].as_str().unwrap();
    let path = format!("/{id}");
    let (_, pinned) = install
        .collection(Method::PATCH, &path, json!({"pinned": true}))
        .await;
    assert_eq!(pinned["pinned"], true);
    assert_eq!(pinned["revision"], 1);
    let snapshot = install.dir.path().join("snapshot.sqlite");
    let writer = lattice_base::store::open_read_write(db.path()).unwrap();
    lattice_base::store::backup_database(&writer, &snapshot).unwrap();
    drop(writer);
    assert_eq!(
        install
            .call(
                Method::DELETE,
                &format!("/api/collections{path}"),
                "personal",
                &install.other,
                json!({})
            )
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let node = install.add_note("Existing Brain node", ALICE, "personal", "workspace");
    assert_eq!(
        install.collection(Method::DELETE, &path, json!({})).await.0,
        StatusCode::OK
    );
    assert!(db
        .with_read_conn(|conn| Ok(conn.query_row(
            "SELECT id FROM nodes WHERE id = ?",
            [&node],
            |row| row.get::<_, String>(0)
        )?))
        .is_ok());
    db.with_maintenance(|| {
        restore_database(&snapshot, db.path()).unwrap();
        db.discard_idle_handles();
        db.bump_generation();
    })
    .unwrap();
    let (_, restored) = install.collection(Method::GET, "", json!({})).await;
    assert_eq!(restored["collections"], json!([pinned]));

    db.with_write_txn(|txn| {
        txn.execute(
            "WITH RECURSIVE sequence(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM sequence WHERE i<198)
            INSERT INTO saved_collections SELECT 'fixture-'||i, owner, 'team', name, query, filters, pinned, revision, last_seen_at, created_at, updated_at
            FROM saved_collections, sequence WHERE id = ?", [id],
        )?;
        Ok(())
    }).unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let install = install.clone();
        let input = input.clone();
        tasks.spawn(async move { install.collection(Method::POST, "", input).await.0 });
    }
    let mut accepted = 0;
    while let Some(status) = tasks.join_next().await {
        let status = status.unwrap();
        assert!(status == StatusCode::OK || status == StatusCode::CONFLICT);
        accepted += usize::from(status == StatusCode::OK);
    }
    assert_eq!(accepted, 1);
}

#[tokio::test]
async fn every_run_checks_current_membership_and_the_acknowledgement_checks_revision() {
    let install = Install::start().await;
    let shared = install.add_note("Team Launch", ALICE, "team", "workspace");
    let own_private = install.add_note("Alice Private Launch", ALICE, "team", "private");
    let foreign = install.add_note("Bob Private Launch", BOB, "team", "private");
    let (_, saved) = install
        .collection(Method::POST, "", fixture()["create"].clone())
        .await;
    let path = format!("/{}", saved["id"].as_str().unwrap());
    let run = format!("{path}/run");
    let seen = format!("{path}/seen");
    let (status, initial) = install.collection(Method::POST, &run, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{initial}");
    let ids = match_ids(&initial);
    assert!(ids.contains(shared.as_str()), "{initial}");
    assert!(ids.contains(own_private.as_str()), "{initial}");
    assert!(!ids.contains(foreign.as_str()), "{initial}");
    assert_eq!(initial["new_count"], ids.len());
    assert_eq!(initial["change"]["first_run"], true, "{initial}");
    let graph_path = "/knowledge-graph/graph?layout=precomputed&limit=500";
    let (_, graph) = install
        .call(Method::GET, graph_path, "team", &install.token, json!({}))
        .await;
    let (_, peer_graph) = install
        .call(Method::GET, graph_path, "team", &install.other, json!({}))
        .await;
    for (view, allowed, hidden) in [
        (&graph, &own_private, &foreign),
        (&peer_graph, &foreign, &own_private),
    ] {
        let nodes = view["nodes"].as_array().unwrap();
        assert!(nodes
            .iter()
            .any(|node| node["id"] == *allowed && node["position"]["x"].is_number()));
        assert!(nodes.iter().all(|node| node["id"] != *hidden));
    }
    let (_, listed) = install.collection(Method::GET, "", json!({})).await;
    assert_eq!(listed["collections"][0]["last_seen_at"], Value::Null);
    assert_eq!(
        install
            .collection(
                Method::POST,
                &seen,
                json!({"run_id": "fabricated", "revision": 1})
            )
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        install
            .collection(Method::POST, &seen, ack(&initial))
            .await
            .0,
        StatusCode::OK
    );

    let before: Vec<String> = install
        .graph
        .store()
        .with_read_conn(|conn| {
            let mut stmt = conn.prepare("SELECT id FROM nodes")?;
            let rows = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            Ok(rows)
        })
        .unwrap();
    let late = install.add_note("Late Fact Launch", ALICE, "personal", "workspace");
    install.graph.store().with_write_txn(|txn| {
        let temporal = json!({"valid_from": "2018-01-01", "recorded_at": "2099-01-01"});
        let mut stmt = txn.prepare("SELECT id FROM nodes")?;
        let all: Vec<String> = stmt.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
        drop(stmt);
        for id in all {
            if !before.contains(&id) {
                txn.execute("UPDATE nodes SET created_at = '2018-01-01' WHERE id = ?", [&id])?;
                txn.execute("UPDATE nodes_v2 SET created_at = '2018-01-01' WHERE id = ?", [&id])?;
            }
        }
        txn.execute("UPDATE nodes SET metadata_json = json_set(metadata_json, '$.temporal', json(?)) WHERE id = ?", rusqlite::params![temporal.to_string(), late])?;
        txn.execute("UPDATE nodes_v2 SET attrs = json_set(attrs, '$.temporal', json(?)) WHERE id = ?", rusqlite::params![temporal.to_string(), late])?;
        Ok(())
    }).unwrap();
    let (_, next) = install.collection(Method::POST, &run, json!({})).await;
    assert_eq!(next["new_count"], 1, "{next}");
    assert_eq!(next["change"]["changed"], true, "{next}");
    assert_eq!(next["change"]["previous_run"], initial["run_id"]);
    assert!(next["change"]["added"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| *id == late));
    let persisted: i64 = install
        .graph
        .store()
        .with_read_conn(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM collection_runs", [], |row| row.get(0))?)
        })
        .unwrap();
    assert_eq!(persisted, 2);
    assert!(next["matches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == late && row["is_new"] == true));
    install.scopes.0.lock().unwrap().remove("team");
    let (_, revoked) = install.collection(Method::POST, &run, json!({})).await;
    let ids = match_ids(&revoked);
    assert!(ids.contains(late.as_str()));
    for hidden in [&shared, &own_private, &foreign] {
        assert!(!ids.contains(hidden.as_str()));
    }
    let (_, updated) = install
        .collection(
            Method::PATCH,
            &path,
            json!({"filters":{"visibility":"private"}}),
        )
        .await;
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["last_seen_at"], Value::Null);
    assert_eq!(
        install.collection(Method::POST, &seen, ack(&next)).await.0,
        StatusCode::CONFLICT
    );
    let (_, narrowed) = install.collection(Method::POST, &run, json!({})).await;
    let ids = match_ids(&narrowed);
    for hidden in [&late, &shared, &own_private, &foreign] {
        assert!(!ids.contains(hidden.as_str()));
    }
}

#[tokio::test]
async fn collections_api_enforces_auth_validation_not_found_and_owner_receipts() {
    let install = Arc::new(Install::start().await);
    let anon = install
        .client
        .get(format!("{}/api/collections", install.origin))
        .send()
        .await
        .unwrap();
    assert!(anon.status() == StatusCode::UNAUTHORIZED || anon.status() == StatusCode::FORBIDDEN);

    let unauthorized_ws = install
        .call(
            Method::GET,
            "/api/collections",
            "unknown-ws",
            &install.token,
            json!({}),
        )
        .await;
    assert_eq!(unauthorized_ws.0, StatusCode::NOT_FOUND);

    let malformed = install
        .client
        .post(format!("{}/api/collections", install.origin))
        .bearer_auth(&install.token)
        .header("x-workspace-id", "personal")
        .header("content-type", "application/json")
        .body("{not-json")
        .send()
        .await
        .unwrap();
    assert!(
        malformed.status() == StatusCode::BAD_REQUEST
            || malformed.status() == StatusCode::UNPROCESSABLE_ENTITY
    );

    for (method, suffix, expected) in [
        (Method::PATCH, "/missing-id", StatusCode::NOT_FOUND),
        (Method::DELETE, "/missing-id", StatusCode::NOT_FOUND),
        (Method::POST, "/missing-id/run", StatusCode::NOT_FOUND),
        (Method::POST, "/missing-id/seen", StatusCode::CONFLICT),
    ] {
        let body = if suffix.ends_with("/seen") {
            json!({"run_id": "x", "revision": 0})
        } else {
            json!({})
        };
        assert_eq!(install.collection(method, suffix, body).await.0, expected);
    }

    let (_, alice_col) = install
        .collection(
            Method::POST,
            "",
            json!({"name": "Alice", "query": "launch"}),
        )
        .await;
    let alice_id = alice_col["id"].as_str().unwrap();
    let (_, bob_col) = install
        .call(
            Method::POST,
            "/api/collections",
            "personal",
            &install.other,
            json!({"name": "Bob", "query": "launch"}),
        )
        .await;
    let bob_id = bob_col["id"].as_str().unwrap();

    assert_eq!(
        install
            .call(
                Method::PATCH,
                &format!("/api/collections/{alice_id}"),
                "personal",
                &install.other,
                json!({"pinned": true})
            )
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    let (_, alice_run) = install
        .collection(Method::POST, &format!("/{alice_id}/run"), json!({}))
        .await;
    for _ in 0..140 {
        let (st, _) = install
            .call(
                Method::POST,
                &format!("/api/collections/{bob_id}/run"),
                "personal",
                &install.other,
                json!({}),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
    }
    assert_eq!(
        install
            .collection(Method::POST, &format!("/{alice_id}/seen"), ack(&alice_run))
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn graph_view_applies_edge_limit_after_workspace_scope_filtering() {
    let install = Arc::new(Install::start().await);
    let a1 = install.add_note("Alice A", ALICE, "personal", "private");
    let a2 = install.add_note("Alice B", ALICE, "personal", "private");
    let b1 = install.add_note("Bob A", BOB, "personal", "private");
    let b2 = install.add_note("Bob B", BOB, "personal", "private");
    let now = "2026-01-01T00:00:00Z";
    install
        .graph
        .store()
        .with_write_txn(|txn| {
            for idx in 0..=lattice_search::graph_layout::MAX_EDGES {
                let id = format!("edge-bob-{idx}");
                let kind = format!("RELATES_{idx}");
                txn.execute(
                    "INSERT INTO edges (id, from_node, to_node, type, weight, metadata_json, created_at) VALUES (?1, ?2, ?3, ?4, 100.0, '{}', ?5)",
                    rusqlite::params![id, b1, b2, kind, now],
                )?;
                txn.execute(
                    "INSERT INTO edges_v2 (id, source, target, type, weight, metadata, created_at) VALUES (?1, ?2, ?3, ?4, 100.0, '{}', ?5)",
                    rusqlite::params![id, b1, b2, kind, now],
                )?;
            }
            txn.execute(
                "INSERT INTO edges (id, from_node, to_node, type, weight, metadata_json, created_at) VALUES ('edge-alice', ?1, ?2, 'RELATES_TO', 1.0, '{}', ?3)",
                rusqlite::params![a1, a2, now],
            )?;
            txn.execute(
                "INSERT INTO edges_v2 (id, source, target, type, weight, metadata, created_at) VALUES ('edge-alice', ?1, ?2, 'RELATES_TO', 1.0, '{}', ?3)",
                rusqlite::params![a1, a2, now],
            )?;
            Ok(())
        })
        .unwrap();
    let (status, graph) = install
        .call(
            Method::GET,
            "/knowledge-graph/graph?layout=precomputed&limit=500",
            "personal",
            &install.token,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    let edges = graph["edges"].as_array().unwrap();
    assert!(
        edges.iter().any(|edge| edge["id"] == "edge-alice"),
        "low-weight authorized edge must survive higher-weight unauthorized edges: {graph}"
    );
}

fn match_ids(value: &Value) -> BTreeSet<&str> {
    value["matches"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect()
}

fn ack(value: &Value) -> Value {
    json!({"run_id": value["run_id"], "revision": value["revision"]})
}
