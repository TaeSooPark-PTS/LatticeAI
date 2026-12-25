use std::collections::HashMap;

use lattice_auth::{AuthConfig, AuthState};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_store_api::graph::{ChunkPiece, IngestContentRequest};
use serde_json::Map;

use super::*;

pub(crate) struct Brain {
    dir: tempfile::TempDir,
    pub(crate) writer: GraphWriter,
}

impl Brain {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("knowledge_graph.sqlite")).unwrap());
        let writer = GraphWriter::open(store, dir.path().join("blobs")).unwrap();
        Self { dir, writer }
    }

    pub(crate) fn add(&self, workspace: &str, uri: &str, passages: &[&str]) -> String {
        let chunks = passages
            .iter()
            .map(|text| ChunkPiece {
                text: (*text).into(),
                fields: Map::new(),
                embedding: None,
            })
            .collect();
        self.writer
            .ingest_content_superseding(&IngestContentRequest {
                source_type: "note".into(),
                title: "계약서".into(),
                text: passages.join("\n"),
                source_uri: Some(uri.into()),
                node_type: Some("Document".into()),
                workspace_id: Some(workspace.into()),
                chunks,
                ..Default::default()
            })
            .unwrap()
            .node_id
    }

    fn passages(&self, document: &str, workspace: &str) -> Vec<SegmentView> {
        self.writer
            .store()
            .with_read_conn(|conn| {
                document_passages(conn, document, &Scope::for_workspace(workspace))
            })
            .unwrap()
            .unwrap_or_default()
    }

    fn states(&self, asked: &[SegmentRef], workspace: &str) -> Vec<SegmentState> {
        self.writer
            .store()
            .with_read_conn(|conn| segment_views(conn, asked, &Scope::for_workspace(workspace)))
            .unwrap()
            .iter()
            .map(|view| view.state)
            .collect()
    }

    /// Serves the routes for as long as the returned task runs.
    async fn serve(&self) -> (String, tokio::task::JoinHandle<()>) {
        let runtime = RuntimeConfig::resolve(self.dir.path().to_str(), None, None, None);
        let env = HashMap::from([("LATTICEAI_REQUIRE_AUTH".into(), "0".into())]);
        let mut config = AuthConfig::from_map(&env, None);
        config.data_dir = self.dir.path().to_owned();
        let store = Arc::clone(self.writer.store());
        let state = RetrievalApiState::new(AuthState::new(config), Some(store), runtime)
            .with_graph(self.writer.clone());
        let state = Arc::new(state);
        let app = router(Arc::clone(&state)).merge(crate::references_api::router(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (origin, server)
    }

    pub(crate) async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let (origin, server) = self.serve().await;
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let response = reqwest::Client::new()
            .request(method, format!("{origin}{path}"))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = response.bytes().await.unwrap();
        server.abort();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }
}

#[test]
fn a_passage_follows_the_document_it_was_taken_from() {
    let brain = Brain::new();
    let document = brain.add("w1", "/a.md", &["제1조 목적", "제2조 금액 100만 원"]);
    let first = brain.passages(&document, "w1");
    assert_eq!(first.len(), 2);
    assert_eq!(first[1].excerpt, "제2조 금액 100만 원");
    assert_eq!(first[1].title, "계약서");
    let asked: Vec<SegmentRef> = first.iter().map(|view| view.reference.clone()).collect();
    assert_eq!(brain.states(&asked, "w1"), [SegmentState::Current; 2]);
    assert_eq!(brain.states(&asked, "w2"), [SegmentState::Missing; 2]);
    assert!(brain.passages(&document, "w2").is_empty());

    let next = brain.add("w1", "/a.md", &["제1조 목적", "제2조 금액 200만 원"]);
    assert_ne!(
        brain.passages(&next, "w1")[0].reference.revision,
        asked[0].revision
    );
    assert_eq!(brain.states(&asked, "w1")[1], SegmentState::Superseded);
    let unknown = SegmentRef {
        segment_id: "chunk:none".into(),
        ..brain.passages(&next, "w1")[0].reference.clone()
    };
    assert_eq!(brain.states(&[unknown], "w1"), [SegmentState::Missing]);
}

#[test]
fn only_embedded_pictures_are_previews() {
    let brain = Brain::new();
    let ids = [
        ("a", "data:image/png;base64,AA"),
        ("b", "https://x.test/a.png"),
    ]
    .map(|(name, thumbnail)| {
        let id = brain.add("w1", name, &["사진"]);
        brain
            .writer
            .store()
            .with_write_conn(|conn| {
                conn.execute(
                    "UPDATE nodes SET type = 'Image', metadata_json = \
                         json_set(metadata_json, '$.thumbnail', ?2) WHERE id = ?1",
                    [id.as_str(), thumbnail],
                )?;
                Ok(())
            })
            .unwrap();
        id
    });
    let views = brain
        .writer
        .store()
        .with_read_conn(|conn| media_views(conn, &ids, &Scope::for_workspace("w1")))
        .unwrap();
    assert_eq!(views[0]["thumbnail_url"], "data:image/png;base64,AA");
    assert_eq!(views[0]["media_type"], "image");
    assert_eq!(views[1]["thumbnail_url"], Value::Null);
}

#[tokio::test]
async fn a_board_is_saved_only_over_the_version_it_was_opened_at() {
    let brain = Brain::new();
    let path = "/canvas/boards/main";
    let content = json!({"schema": BOARD_SCHEMA, "cards": [], "links": []}).to_string();
    let write =
        |base: i64, name: &str| json!({"name": name, "base_version": base, "content": content});
    assert_eq!(brain.call("GET", path, Value::Null).await.0, 404);
    let (status, saved) = brain.call("PUT", path, write(0, "지도")).await;
    assert_eq!((status, &saved["version"]), (200, &json!(1)));
    let (status, refused) = brain.call("PUT", path, write(0, "지도")).await;
    assert_eq!((status, &refused["version"]), (409, &json!(1)));
    let (status, saved) = brain.call("PUT", path, write(1, "새 지도")).await;
    assert_eq!((status, &saved["version"]), (200, &json!(2)));
    let (_, opened) = brain.call("GET", path, Value::Null).await;
    assert_eq!(opened["content"], json!(content));
    let (_, listed) = brain.call("GET", "/canvas/boards", Value::Null).await;
    assert_eq!(listed["boards"][0]["name"], "새 지도");
    assert_eq!(listed["boards"][0]["content"], Value::Null);
    let (_, elsewhere) = brain
        .call("GET", "/canvas/boards?workspace_id=other", Value::Null)
        .await;
    assert_eq!(elsewhere["boards"], json!([]));
    let foreign = json!({"name": "x", "base_version": 2, "content": "{}"});
    assert_eq!(brain.call("PUT", path, foreign).await.0, 400);
    assert_eq!(
        brain
            .call("PUT", "/canvas/boards/a.b", write(0, "x"))
            .await
            .0,
        400
    );
    assert_eq!(brain.call("DELETE", path, Value::Null).await.0, 204);
    assert_eq!(brain.call("DELETE", path, Value::Null).await.0, 404);
}

#[tokio::test]
async fn the_routes_answer_for_passages_and_media() {
    let brain = Brain::new();
    let document = brain.add("w1", "/a.md", &["첫 구절"]);
    let (status, listed) = brain
        .call(
            "GET",
            &format!("/canvas/segments?document_id={document}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, 200);
    let reference = &listed["segments"][0]["ref"];
    let (_, asked) = brain
        .call("POST", "/canvas/segments", json!({"refs": [reference]}))
        .await;
    assert_eq!(asked["segments"][0]["state"], "current");
    let (_, media) = brain
        .call(
            "POST",
            "/canvas/media",
            json!({"asset_ids": [document, "none"]}),
        )
        .await;
    assert_eq!(media["media"][0]["media_type"], "document");
    let many = vec!["x"; MAX_ASKED + 1];
    let refused = brain
        .call("POST", "/canvas/media", json!({"asset_ids": many}))
        .await;
    assert_eq!(refused.0, 422);
    let missing = brain
        .call("GET", "/canvas/segments?document_id=none", Value::Null)
        .await;
    assert_eq!(missing.0, 404);
}
