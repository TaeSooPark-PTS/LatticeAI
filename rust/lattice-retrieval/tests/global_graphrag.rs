use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use lattice_auth::{AuthConfig, AuthState};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_knowledge::graph_write::types::IngestContentRequest;
use lattice_knowledge::graph_write::GraphWriter;
use lattice_retrieval::search_api::{AllowedScopes, RetrievalApiState};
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

fn seed_topics(install: &Install) -> (Vec<String>, Vec<String>) {
    let leiden: Vec<String> = (0..5)
        .map(|i| {
            install.note(
                &format!("Leiden note {i}"),
                &format!("Leiden community detection refines partitions so every community stays connected. Modularity gain guides local moving in pass {i}."),
                ALICE,
                "workspace",
            )
        })
        .collect();
    let hnsw: Vec<String> = (0..5)
        .map(|i| {
            install.note(
                &format!("Vector index note {i}"),
                &format!("HNSW layers trade memory for recall when the vector index answers nearest neighbour queries in shard {i}."),
                ALICE,
                "workspace",
            )
        })
        .collect();
    install.clique(&leiden);
    install.clique(&hnsw);
    install.link(&[(leiden[0].as_str(), hnsw[0].as_str())]);
    (leiden, hnsw)
}

#[tokio::test]
async fn an_empty_corpus_abstains_with_an_explicit_fallback() {
    let install = Install::start().await;
    let (status, body) = install
        .call(
            Method::POST,
            "/api/search/global",
            &install.alice,
            json!({"query": "what is in my brain"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["abstained"], true);
    assert_eq!(body["citations"], json!([]));
    assert_eq!(body["grounding"]["should_abstain"], true);
    assert_eq!(
        body["grounding"]["abstention_reason"],
        "no_retrieved_evidence"
    );
    let fallbacks: Vec<&str> = body["fallbacks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(fallbacks.contains(&"empty_corpus"), "{body}");
}

#[tokio::test]
async fn a_topical_question_is_answered_from_the_matching_community_with_citations() {
    let install = Install::start().await;
    let (leiden, hnsw) = seed_topics(&install);
    let (status, body) = install
        .call(
            Method::POST,
            "/api/search/global",
            &install.alice,
            json!({"query": "how does leiden community detection keep communities connected", "max_communities": 3}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["abstained"], false, "{body}");
    let partials = body["community_partials"].as_array().unwrap();
    assert!(!partials.is_empty());
    let top: Vec<&str> = partials[0]["citations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(!top.is_empty());
    assert!(
        top.iter().any(|id| leiden.iter().any(|l| l == id)),
        "{body}"
    );
    assert!(
        body["citations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| top.contains(&c["node_id"].as_str().unwrap()))
            .all(|c| c["title"].as_str().unwrap().starts_with("Leiden note")),
        "{body}"
    );
    let titles: Vec<&str> = body["citations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["title"].as_str())
        .collect();
    assert!(
        titles
            .iter()
            .all(|t| t.starts_with("Leiden note") || t.starts_with("Vector index note")),
        "{body}"
    );
    assert!(!hnsw.is_empty());
    assert!(body["answer"].as_str().unwrap().contains("Leiden"));
    assert!(
        body["grounding"]["claim_support_ratio"].as_f64().unwrap() >= 0.75,
        "{body}"
    );
    assert_eq!(body["synthesis"], "deterministic");
}

#[tokio::test]
async fn an_unrelated_question_abstains_instead_of_guessing() {
    let install = Install::start().await;
    seed_topics(&install);
    let (status, body) = install
        .call(
            Method::POST,
            "/api/search/global",
            &install.alice,
            json!({"query": "banana smoothie recipe ideas"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["abstained"], true, "{body}");
    assert_eq!(body["citations"], json!([]));
}

#[tokio::test]
async fn private_notes_of_another_owner_are_never_cited() {
    let install = Install::start().await;
    let (leiden, _) = seed_topics(&install);
    let secret = install.note(
        "Alice private Leiden diary",
        "Leiden community detection secret codename obsidianfalcon stays private.",
        ALICE,
        "private",
    );
    install.link(&[
        (secret.as_str(), leiden[1].as_str()),
        (secret.as_str(), leiden[2].as_str()),
    ]);
    let query = json!({"query": "leiden community detection codename obsidianfalcon"});
    let (_, bob) = install
        .call(
            Method::POST,
            "/api/search/global",
            &install.bob,
            query.clone(),
        )
        .await;
    let bob_evidence =
        json!([bob["citations"], bob["community_partials"], bob["answer"]]).to_string();
    assert!(!bob_evidence.contains(&secret), "{bob}");
    assert!(!bob_evidence.contains("private Leiden diary"), "{bob}");
    assert!(!bob_evidence.contains("obsidianfalcon"), "{bob}");
    let (_, alice) = install
        .call(Method::POST, "/api/search/global", &install.alice, query)
        .await;
    assert!(
        alice["citations"]
            .to_string()
            .contains("private Leiden diary"),
        "{alice}"
    );
}

#[tokio::test]
async fn requests_are_validated_and_scoped() {
    let install = Install::start().await;
    let (status, _) = install
        .call(
            Method::POST,
            "/api/search/global",
            &install.alice,
            json!({"level": 1}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = install
        .call(
            Method::POST,
            "/api/search/global",
            &install.alice,
            json!({"query": "x", "workspace_id": "elsewhere"}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
