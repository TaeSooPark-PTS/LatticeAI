use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_harness_api::retrieval::{RetrievalChannel, RetrievalQuery, Retriever};
use lattice_rag::{query_scope, GraphSource, HybridRetriever};
use lattice_store_api::graph::NodeSpec;
use serde_json::{json, Map};

fn node(id: &str, owner: &str, visibility: Option<&str>, summary: &str) -> NodeSpec {
    let mut metadata = Map::new();
    metadata.insert("workspace_id".into(), json!("team"));
    if let Some(value) = visibility {
        metadata.insert("visibility".into(), json!(value));
    }
    NodeSpec {
        id: id.into(),
        node_type: "Document".into(),
        title: id.into(),
        summary: summary.into(),
        metadata,
        raw: Map::new(),
        owner: Some(owner.into()),
        workspace_id: Some("team".into()),
        visibility: visibility.map(str::to_string),
    }
}

fn seed(dir: &std::path::Path) {
    let store = Arc::new(Store::open(&dir.join(lattice_base::paths::DB_FILE_NAME)).expect("store"));
    let writer = GraphWriter::open(store, dir.join("blobs")).expect("writer");
    writer
        .upsert_nodes(&[
            node(
                "doc:shared",
                "alice@example.com",
                None,
                "Supplier quote comparison for kiln bricks shared with the team.",
            ),
            node(
                "doc:bob-private",
                "bob@example.com",
                Some("private"),
                "Supplier quote comparison for kiln bricks with private negotiation notes.",
            ),
        ])
        .expect("seed");
}

fn query(viewer: Option<&str>) -> RetrievalQuery {
    let mut query = RetrievalQuery::hybrid("supplier quote comparison kiln bricks", 10)
        .scoped(Some("team"), viewer);
    query.channels = vec![RetrievalChannel::Bm25];
    query.rerank = false;
    query.expand_parents = false;
    query
}

async fn ids(dir: &std::path::Path, viewer: Option<&str>) -> Vec<String> {
    let retriever = HybridRetriever::new(GraphSource::in_data_dir(dir));
    let result = retriever.retrieve(query(viewer)).await.expect("retrieve");
    result
        .chunks
        .into_iter()
        .map(|chunk| chunk.chunk_id.as_str().to_string())
        .collect()
}

#[tokio::test]
async fn another_members_private_document_never_reaches_the_harness() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let alice = ids(dir.path(), Some("Alice@Example.com")).await;
    assert!(alice.iter().any(|id| id == "doc:shared"), "{alice:?}");
    assert!(!alice.iter().any(|id| id == "doc:bob-private"), "{alice:?}");
    let bob = ids(dir.path(), Some("bob@example.com")).await;
    assert!(bob.iter().any(|id| id == "doc:bob-private"), "{bob:?}");
}

#[test]
fn a_viewer_without_a_workspace_is_scoped_to_the_default_workspace() {
    let scoped = query_scope(&RetrievalQuery::hybrid("x", 1).scoped(None, Some("a@x")));
    let allowed = scoped.allowed_workspaces.expect("scoped");
    assert!(allowed.contains(lattice_graph_store::DEFAULT_WORKSPACE_ID));
    assert_eq!(
        lattice_graph_store::scope_viewer(Some(&allowed)),
        Some("a@x")
    );
    assert!(scoped.include_legacy_global);
    let open = query_scope(&RetrievalQuery::hybrid("x", 1));
    assert!(open.allowed_workspaces.is_none());
}
