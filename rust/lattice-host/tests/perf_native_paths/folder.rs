use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::http::{HeaderMap, Request};
use lattice_auth::{AuthConfig, AuthState};
use lattice_base::inference::worker::WorkerSeamClient;
use lattice_base::store::{RuntimeConfig, Store};
use lattice_ingest::local_files_api::{self, LocalFilesState};
use lattice_knowledge::graph_write::GraphWriter;
use serde_json::{json, Value};
use tower::ServiceExt;

pub(super) const FILES: usize = 1_000;

pub(super) fn seed(directory: &Path, cases: &[Value]) {
    let mixed: Vec<_> = cases
        .iter()
        .filter(|case| !case["id"].as_str().unwrap().starts_with("rag-"))
        .collect();
    for index in 0..FILES {
        let case = mixed[index % mixed.len()];
        let text = case["text"].as_str().unwrap();
        std::fs::write(
            directory.join(format!("note-{index:04}.md")),
            format!("# Entry {index}\n\n{text}\n"),
        )
        .unwrap();
    }
}

pub(super) async fn ingest(
    folder: &Path,
    worker: &WorkerSeamClient,
    mut stop_worker: Option<&mut std::process::Child>,
) -> f64 {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("knowledge_graph.sqlite")).unwrap());
    let graph = GraphWriter::open(store.clone(), temp.path().join("blobs")).unwrap();
    let config = AuthConfig {
        require_auth: false,
        data_dir: temp.path().into(),
        ..AuthConfig::default()
    };
    let auth = AuthState::new(config);
    let runtime = RuntimeConfig::resolve(
        temp.path().to_str(),
        None,
        Some(worker.origin()),
        Some(temp.path()),
    );
    let state = LocalFilesState::new(auth, Some(store.clone()), runtime)
        .with_graph(graph)
        .with_seam(worker.clone());
    let headers = HeaderMap::new();
    let user = state.require_user(&headers).unwrap();
    let requested = state
        .permissions()
        .probe(folder.to_str().unwrap(), "read", &user, "");
    let token = requested["approval_token"].as_str().unwrap();
    assert!(state.permissions().approve(token));
    let router = local_files_api::router(Arc::new(state));
    let request = Request::post("/api/ingestion/folder")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"path": folder, "approved": true, "approval_token": token}).to_string(),
        ))
        .unwrap();
    let started = Instant::now();
    let run = tokio::spawn(router.oneshot(request));
    if let Some(worker) = stop_worker.as_mut() {
        loop {
            let documents: i64 = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT COUNT(*) FROM nodes WHERE type='Document'",
                        [],
                        |row| row.get(0),
                    )?)
                })
                .await
                .unwrap();
            if documents >= 30 {
                assert!(documents < FILES as i64);
                worker.kill().unwrap();
                worker.wait().unwrap();
                break;
            }
            assert!(
                !run.is_finished(),
                "folder completed before the worker could be stopped"
            );
            assert!(started.elapsed() < Duration::from_secs(30));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    let response = run.await.unwrap().unwrap();
    let elapsed = started.elapsed().as_secs_f64() * 1_000.0;
    let status = response.status();
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert!(status.is_success(), "{status}: {body}");
    assert_eq!(body["ingested"], FILES, "{body}");
    if stop_worker.is_some() {
        let (documents, concepts): (i64, i64) = store
            .read(|db| {
                Ok(db.query_row(
                    "SELECT COUNT(DISTINCT n.id), COUNT(DISTINCT e.to_node)
                 FROM nodes n JOIN edges e ON e.from_node = n.id
                 WHERE n.type = 'Document' AND e.type = 'CONTAINS'
                   AND json_extract(n.metadata_json, '$.extractor') = 'rules-native'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .await
            .unwrap();
        assert!(
            documents >= 100 && concepts > 0,
            "{documents} documents, {concepts} concepts"
        );
    }
    elapsed
}
