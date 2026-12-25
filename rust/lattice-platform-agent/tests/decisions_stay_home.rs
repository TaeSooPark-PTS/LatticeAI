use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_graph_store::decision_store::{list_decisions, Asker, DecisionRecord, NewDecision};
use lattice_graph_store::graph_write::device_sync::{scan_shared, SharedPart};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::scenario_store::{list_branches, save_branch};
use lattice_platform::portability::{self, PortabilityState};
use lattice_store_api::graph::IngestContentRequest;
use serde_json::{json, Value};

const ME: Asker<'static> = Asker {
    workspace: "personal",
    person: "me",
};

struct Install {
    dir: tempfile::TempDir,
    graph: GraphWriter,
    origin: String,
}

impl Install {
    async fn start() -> Self {
        std::env::set_var("LATTICEAI_BRAIN_NETWORK", "1");
        let dir = tempfile::tempdir().expect("dir");
        let config = RuntimeConfig::resolve(dir.path().to_str(), None, None, None);
        let store = Arc::new(Store::open(&config.graph_db_path()).expect("store"));
        let graph =
            GraphWriter::open(store, dir.path().join("knowledge_graph_blobs")).expect("graph");
        let mut auth = AuthConfig::from_map(&Default::default(), None);
        auth.data_dir = dir.path().to_path_buf();
        auth.require_auth = false;
        let mut state = PortabilityState::new(AuthState::with_clock(auth, Clock::system()), config);
        state.graph = Some(graph.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("address"));
        let router = portability::router(state);
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { dir, graph, origin }
    }

    async fn call(&self, route: &str, body: Value) -> Value {
        let response = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client")
        .post(format!("{}{route}", self.origin))
        .json(&body)
        .send()
        .await
        .expect("send");
        let status = response.status().as_u16();
        let body: Value = response.json().await.expect("json");
        assert_eq!(status, 200, "{route}: {body}");
        body
    }

    fn decisions(&self) -> Vec<DecisionRecord> {
        self.graph
            .store()
            .with_read_conn(|conn| list_decisions(conn, ME))
            .expect("decisions")
    }

    fn decide(&self, title: &str, shared: bool) -> DecisionRecord {
        let new = NewDecision {
            title: title.into(),
            summary: "한빛번역".into(),
            body: json!({"title": title, "expected": {"probability": 70}}),
            review_on: "2026-12-24".into(),
            shared,
            evidence: Vec::new(),
            replaces: None,
        };
        self.graph.record_decision(ME, &new).expect("decision")
    }
}

#[tokio::test]
async fn a_backup_brings_decisions_back_with_their_guards() {
    let install = Install::start().await;
    let decision = install.decide("번역 업체 선정", false);
    install
        .graph
        .record_decision_outcome(ME, &decision.decision_id, |_| {
            Ok((json!({}), json!({"came_true": true})))
        })
        .expect("outcome");
    let branch = json!({"variables": [{"name": "분량", "base": "300쪽", "changed": "450쪽"}]});
    let saved = install
        .graph
        .store()
        .with_write_conn(|conn| save_branch(conn, "personal", "me", "분량이 늘면", None, &branch))
        .expect("branch");
    let secret = json!({"passphrase": "fixture password"});
    let archived = install
        .call("/api/knowledge-graph/archive", secret.clone())
        .await;
    assert_eq!(archived["manifest"]["ledgers"]["decision_records"], 1);
    assert_eq!(archived["manifest"]["ledgers"]["decision_outcomes"], 1);
    let path = PathBuf::from(archived["path"].as_str().expect("path"));
    install.decide("나중 결정", false);
    install
        .graph
        .store()
        .with_write_conn(|conn| save_branch(conn, "personal", "me", "나중", None, &branch))
        .expect("later branch");
    assert_eq!(install.decisions().len(), 2);

    let mut restore = secret;
    restore["path"] = json!(path);
    restore["confirm"] = json!(true);
    install
        .call("/api/knowledge-graph/archive/restore", restore)
        .await;
    let branches = install
        .graph
        .store()
        .with_write_conn(|conn| list_branches::<Value>(conn, "personal", "me"))
        .expect("branches");
    assert_eq!(branches, vec![saved]);
    let restored = install.decisions();
    assert_eq!(restored.len(), 1);
    assert!(restored[0].intact);
    assert_eq!(restored[0].outcomes.len(), 1);
    let database: &Path = &install.dir.path().join("knowledge_graph.sqlite");
    let conn = rusqlite::Connection::open(database).expect("database");
    let refused = conn
        .execute("DELETE FROM decision_records", [])
        .expect_err("guarded");
    assert!(refused.to_string().contains("cannot be deleted"));
}

#[tokio::test]
async fn neither_a_share_nor_a_paired_device_gets_a_decision_or_its_probability() {
    let install = Install::start().await;
    install.decide("혼자 보는 결정", false);
    let shared = install.decide("팀이 보는 결정", true);
    let reply = install
        .call(
            "/api/knowledge-graph/share/export",
            json!({"node_types": ["Decision"], "node_ids": [shared.node_id], "workspace_id": "personal"}),
        )
        .await;
    assert_eq!(reply["bundle"]["nodes"], json!([]), "{reply}");
    assert!(!reply.to_string().contains("probability"));

    install
        .graph
        .ingest_content_superseding(&IngestContentRequest {
            source_type: "note".into(),
            title: "공유하는 메모".into(),
            text: "공유하는 글".into(),
            source_uri: Some("/vault/note.md".into()),
            workspace_id: Some("personal".into()),
            ..Default::default()
        })
        .expect("note");
    let mut sent = Vec::new();
    let part = SharedPart {
        workspace: "personal".into(),
        ..Default::default()
    };
    install
        .graph
        .store()
        .with_read_conn(|conn| {
            scan_shared(conn, &part, &mut |document| {
                sent.push(document.name);
                Ok(())
            })
        })
        .expect("scan");
    assert!(
        sent.iter().all(|name| !name.contains("decision")),
        "{sent:?}"
    );

    let dump = install
        .graph
        .store()
        .with_read_conn(|conn| {
            let mut found =
                conn.prepare("SELECT summary || metadata_json || raw_json FROM nodes")?;
            let rows = found
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .expect("nodes");
    assert!(dump.iter().all(|text| !text.contains("probability")));
}
