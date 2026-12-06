use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use lattice_auth::{AuthConfig, AuthState};
use lattice_core::graph_write::types::IngestContentRequest;
use lattice_core::graph_write::GraphWriter;
use lattice_retrieval::search_api::{AllowedScopes, RetrievalApiState};
use lattice_store::{RuntimeConfig, Store};
use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};

const ALICE: &str = "alice@communities.test";
const BOB: &str = "bob@communities.test";

struct Scopes(BTreeSet<String>);

impl AllowedScopes for Scopes {
    fn allowed_scopes(&self, _: &str) -> BTreeSet<String> {
        self.0.clone()
    }
}

struct Install {
    _dir: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
    origin: String,
    client: Client,
    alice: String,
    bob: String,
    graph: GraphWriter,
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
            let id = lattice_auth::stable_user_id(email);
            let row = json!({"email": email, "id": id, "role": "user", "disabled": false});
            users.insert(email, row.as_object().unwrap().clone());
        }
        auth.users().save(&users);
        let alice = auth
            .sessions()
            .create(&lattice_auth::stable_user_id(ALICE), Some(ALICE));
        let bob = auth
            .sessions()
            .create(&lattice_auth::stable_user_id(BOB), Some(BOB));
        let scopes = Arc::new(Scopes(BTreeSet::from(["personal".to_string()])));
        let state = Arc::new(
            RetrievalApiState::new(auth, Some(store), runtime)
                .with_graph(graph.clone())
                .with_scopes(scopes),
        );
        let router = lattice_retrieval::search_api::router(state.clone())
            .merge(lattice_retrieval::knowledge_graph_api::router(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            _dir: dir,
            server,
            origin,
            client: Client::new(),
            alice,
            bob,
            graph,
        }
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let response = self
            .client
            .request(method, format!("{}{path}", self.origin))
            .bearer_auth(token)
            .header("x-workspace-id", "personal")
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        let status = response.status();
        (
            status,
            serde_json::from_str(&response.text().await.unwrap()).unwrap(),
        )
    }

    fn note(&self, title: &str, text: &str, owner: &str, visibility: &str) -> String {
        self.graph
            .ingest_content(&IngestContentRequest {
                source_type: "note".into(),
                title: title.into(),
                text: text.into(),
                owner: Some(owner.into()),
                workspace_id: Some("personal".into()),
                visibility: Some(visibility.into()),
                ..Default::default()
            })
            .unwrap()
            .node_id
    }

    fn link(&self, pairs: &[(&str, &str)]) {
        self.graph
            .store()
            .with_write_txn(|txn| {
                for (index, (from, to)) in pairs.iter().enumerate() {
                    let id = format!("edge-{from}-{to}-{index}");
                    let kind = format!("RELATES_{index}");
                    txn.execute(
                        "INSERT INTO edges (id, from_node, to_node, type, weight, metadata_json, created_at) VALUES (?1, ?2, ?3, ?4, 1.0, '{}', '2026-01-01T00:00:00Z')",
                        rusqlite::params![id, from, to, kind],
                    )?;
                    txn.execute(
                        "INSERT INTO edges_v2 (id, source, target, type, weight, metadata, created_at) VALUES (?1, ?2, ?3, ?4, 1.0, '{}', '2026-01-01T00:00:00Z')",
                        rusqlite::params![id, from, to, kind],
                    )?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn clique(&self, ids: &[String]) {
        let mut pairs = Vec::new();
        for a in 0..ids.len() {
            for b in (a + 1)..ids.len() {
                pairs.push((ids[a].as_str(), ids[b].as_str()));
            }
        }
        self.link(&pairs);
    }
}

fn distance(a: &Value, b: &Value) -> f64 {
    ["x", "y", "z"]
        .iter()
        .map(|k| (a[k].as_f64().unwrap() - b[k].as_f64().unwrap()).powi(2))
        .sum::<f64>()
        .sqrt()
}

#[tokio::test]
async fn precomputed_3d_layout_places_every_node_inside_its_community_hull() {
    let install = Install::start().await;
    let groups: Vec<Vec<String>> = (0..3)
        .map(|g| {
            (0..6)
                .map(|i| {
                    install.note(
                        &format!("Lobe {g} note {i}"),
                        &format!("lobe{g} body {i}"),
                        ALICE,
                        "workspace",
                    )
                })
                .collect()
        })
        .collect();
    for group in &groups {
        install.clique(group);
    }
    let (status, graph) = install
        .call(
            Method::GET,
            "/knowledge-graph/graph?layout=precomputed&dim=3d&limit=500",
            &install.alice,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    let hulls = graph["community_hulls"]
        .as_array()
        .expect("community_hulls");
    assert!(hulls.len() >= 3, "{graph}");
    let nodes = graph["nodes"].as_array().unwrap();
    for node in nodes {
        let position = &node["position3d"];
        assert!(["x", "y", "z"]
            .iter()
            .all(|k| position[k].as_f64().unwrap().is_finite()));
        assert!(
            node["position"].is_object(),
            "2D coordinates stay alongside 3D"
        );
        let community = node["community_id"].as_str().expect("community_id");
        let hull = hulls
            .iter()
            .find(|h| h["community_id"] == community)
            .expect("hull");
        assert!(distance(position, &hull["center"]) <= hull["radius"].as_f64().unwrap() + 1e-9);
    }
    for group in &groups {
        let community: BTreeSet<&str> = nodes
            .iter()
            .filter(|n| group.iter().any(|id| n["id"] == id.as_str()))
            .filter_map(|n| n["community_id"].as_str())
            .collect();
        assert_eq!(community.len(), 1, "a clique shares one lobe");
    }
    let (_, again) = install
        .call(
            Method::GET,
            "/knowledge-graph/graph?layout=precomputed&dim=3d&limit=500",
            &install.alice,
            json!({}),
        )
        .await;
    assert_eq!(again["community_hulls"], graph["community_hulls"]);
    let (_, flat) = install
        .call(
            Method::GET,
            "/knowledge-graph/graph?layout=precomputed&limit=500",
            &install.alice,
            json!({}),
        )
        .await;
    assert!(flat.get("community_hulls").is_none());
    assert!(flat["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|n| n.get("position3d").is_none()));
}

#[tokio::test]
async fn edges_are_truncated_only_after_scope_filtering_in_3d_mode() {
    let install = Install::start().await;
    let a1 = install.note("Alice A", "alpha", ALICE, "private");
    let a2 = install.note("Alice B", "beta", ALICE, "private");
    let b1 = install.note("Bob A", "gamma", BOB, "private");
    let b2 = install.note("Bob B", "delta", BOB, "private");
    let heavy: Vec<(&str, &str)> = (0..=lattice_retrieval_engine::graph_layout::MAX_EDGES)
        .map(|_| (b1.as_str(), b2.as_str()))
        .collect();
    install.link(&heavy);
    install.link(&[(a1.as_str(), a2.as_str())]);
    let (status, graph) = install
        .call(
            Method::GET,
            "/knowledge-graph/graph?layout=precomputed&dim=3d&limit=500",
            &install.alice,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{graph}");
    let text = graph.to_string();
    assert!(
        !text.contains(&b1) && !text.contains(&b2),
        "foreign private nodes leaked"
    );
    let edges = graph["edges"].as_array().unwrap();
    assert!(edges.len() <= lattice_retrieval_engine::graph_layout::MAX_EDGES);
    assert!(
        edges
            .iter()
            .any(|e| e["from"] == a1.as_str() && e["to"] == a2.as_str()),
        "{graph}"
    );
    let hulls = graph["community_hulls"].as_array().unwrap();
    assert!(hulls
        .iter()
        .all(|h| h["member_count"].as_u64().unwrap() >= 1));
    let (_, bob) = install
        .call(
            Method::GET,
            "/knowledge-graph/graph?layout=precomputed&dim=3d",
            &install.bob,
            json!({}),
        )
        .await;
    assert!(!bob.to_string().contains(&a1), "{bob}");
}
