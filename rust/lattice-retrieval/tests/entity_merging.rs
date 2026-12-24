#[allow(dead_code)]
mod common;

use common::brain::Install;
use serde_json::{json, Value};

const TABLES: [&str; 4] = ["nodes", "nodes_v2", "edges", "edges_v2"];

async fn send(install: &Install, method: &str, path: &str, body: Value) -> (u16, Value) {
    let cookie = format!("session_token={}", install.token);
    let (status, _, text) = install
        .issue(&json!({
            "method": method,
            "path": path,
            "query": {},
            "request_headers": {"cookie": cookie, "x-lattice-language": "ko"},
            "request_body": body,
        }))
        .await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn call(install: &Install, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = send(install, method, path, body).await;
    assert_eq!(status, 200, "{method} {path}: {value}");
    value
}

fn writer(install: &Install) -> lattice_graph_store::graph_write::GraphWriter {
    let store =
        lattice_base::store::Store::open(&install.data_dir().join("knowledge_graph.sqlite"))
            .expect("store");
    lattice_graph_store::graph_write::GraphWriter::open(
        std::sync::Arc::new(store),
        install.data_dir().join("knowledge_graph_blobs"),
    )
    .expect("writer")
}

fn seed(install: &Install) {
    let node = |id: &str, kind: &str, title: &str| {
        serde_json::from_value(json!({
            "id": id, "node_type": kind, "title": title,
            "summary": "번역과 감수를 맡은 회사", "workspace_id": "personal"
        }))
        .expect("node")
    };
    let writer = writer(install);
    writer
        .upsert_nodes(&[
            node("org-1", "Organization", "한빛번역 주식회사"),
            node("org-2", "Organization", "한빛-번역 주식회사"),
            node("doc-9", "Document", "번역 견적서"),
        ])
        .expect("nodes");
    let edge = serde_json::from_value(
        json!({"from_node": "doc-9", "to_node": "org-2", "edge_type": "MENTIONS"}),
    )
    .expect("edge");
    writer.upsert_edges(&[edge]).expect("edges");
}

fn graph(install: &Install) -> Vec<String> {
    let conn =
        rusqlite::Connection::open(install.data_dir().join("knowledge_graph.sqlite")).expect("db");
    let mut rows = Vec::new();
    for table in TABLES {
        let mut all = conn
            .prepare(&format!("SELECT * FROM {table}"))
            .expect("table");
        let width = all.column_count();
        let mut found = all.query([]).expect("rows");
        while let Some(row) = found.next().expect("row") {
            let cells: Vec<String> = (0..width)
                .map(|at| format!("{:?}", row.get_ref(at).expect("cell")))
                .collect();
            rows.push(format!("{table}|{}", cells.join("|")));
        }
    }
    rows.sort();
    rows
}

fn mentions(value: &Value, left: &str, right: &str) -> bool {
    value.as_array().expect("list").iter().any(|item| {
        let text = item.to_string();
        text.contains(left) && text.contains(right)
    })
}

#[tokio::test]
async fn a_merge_can_be_undone_exactly_and_the_rejected_pair_stays_away() {
    let install = Install::start().await;
    seed(&install);
    let listed = call(
        &install,
        "GET",
        "/api/brain/entities/candidates",
        Value::Null,
    )
    .await;
    assert!(mentions(&listed["candidates"], "org-1", "org-2"));
    let duplicates = call(&install, "GET", "/api/brain/duplicates", Value::Null).await;
    let everywhere = duplicates.to_string();
    assert!(everywhere.contains("org-1") && everywhere.contains("org-2"));

    let before = graph(&install);
    let pair = json!({"canonical_id": "org-1", "duplicate_id": "org-2"});
    let merged = call(&install, "POST", "/api/brain/entities/merge", pair.clone()).await;
    assert_eq!(merged["canonical_title"], "한빛번역 주식회사");
    assert_ne!(graph(&install), before);
    let listed = call(
        &install,
        "GET",
        "/api/brain/entities/candidates",
        Value::Null,
    )
    .await;
    assert!(!mentions(&listed["candidates"], "org-1", "org-2"));

    let undo = json!({"merge_id": merged["merge_id"]});
    call(
        &install,
        "POST",
        "/api/brain/entities/rollback",
        undo.clone(),
    )
    .await;
    assert_eq!(graph(&install), before);
    let (status, refused) = send(&install, "POST", "/api/brain/entities/rollback", undo).await;
    assert_eq!(
        (status, &refused["detail"]),
        (422, &json!("이미 되돌린 합치기입니다."))
    );

    let listed = call(
        &install,
        "GET",
        "/api/brain/entities/candidates",
        Value::Null,
    )
    .await;
    assert!(!mentions(&listed["candidates"], "org-1", "org-2"));
    assert_eq!(listed["rejected"][0]["title_b"], "한빛-번역 주식회사");
    let duplicates = call(&install, "GET", "/api/brain/duplicates", Value::Null).await;
    assert!(!mentions(&duplicates["exact_groups"], "org-1", "org-2"));
    assert!(!mentions(&duplicates["near_pairs"], "org-1", "org-2"));
    let (status, refused) = send(&install, "POST", "/api/brain/entities/merge", pair).await;
    assert_eq!(status, 422);
    assert!(refused["detail"]
        .as_str()
        .expect("detail")
        .contains("서로 다르다고"));
}

#[tokio::test]
async fn a_pair_can_be_rejected_without_merging_and_offered_again() {
    let install = Install::start().await;
    seed(&install);
    let pair = json!({"canonical_id": "org-2", "duplicate_id": "org-1", "reason": "다른 회사"});
    let answer = call(&install, "POST", "/api/brain/entities/reject", pair.clone()).await;
    assert_eq!(answer["rejected"][0]["reason"], "다른 회사");
    let listed = call(
        &install,
        "GET",
        "/api/brain/entities/candidates",
        Value::Null,
    )
    .await;
    assert!(!mentions(&listed["candidates"], "org-1", "org-2"));

    let path = "/api/brain/entities/reject/withdraw";
    let answer = call(&install, "POST", path, pair.clone()).await;
    assert_eq!(answer["rejected"], json!([]));
    let listed = call(
        &install,
        "GET",
        "/api/brain/entities/candidates",
        Value::Null,
    )
    .await;
    assert!(mentions(&listed["candidates"], "org-1", "org-2"));
    assert_eq!(send(&install, "POST", path, pair).await.0, 422);

    let missing = json!({"canonical_id": "org-1", "duplicate_id": "없음"});
    let (status, refused) = send(&install, "POST", "/api/brain/entities/reject", missing).await;
    assert_eq!(
        (status, &refused["detail"]),
        (404, &json!("항목을 찾을 수 없습니다."))
    );
}
