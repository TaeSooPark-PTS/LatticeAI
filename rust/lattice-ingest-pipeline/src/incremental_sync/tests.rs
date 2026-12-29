use super::*;
use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[test]
fn incremental_sync_reuses_unchanged_chunks_handles_moves_and_retires_deleted_paragraphs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(Store::open(&dir.path().join("knowledge_graph.sqlite")).expect("db"));
    let writer = GraphWriter::open(store, dir.path().join("blobs")).expect("open graph writer");
    let embedder = LocalEmbeddingModel::new(384);
    let contract = embedder.contract();

    let embedded_items = AtomicUsize::new(0);
    let mut counting_embed = |texts: &[String]| -> Result<Vec<Vec<f64>>, String> {
        embedded_items.fetch_add(texts.len(), Ordering::SeqCst);
        Ok(texts.iter().map(|t| embedder.embed(t)).collect())
    };

    let p1 = format!("# Sec 1\n{}", "Alpha architecture paragraph. ".repeat(25));
    let p2 = format!("# Sec 2\n{}", "Beta storage engine details. ".repeat(25));
    let p3 = format!(
        "# Sec 3\n{}",
        "Gamma secret obsolete legacy note. ".repeat(25)
    );
    let doc_v1 = format!("{p1}\n\n{p2}\n\n{p3}");

    let r1 = sync_document_incremental(
        &writer,
        &IncrementalSyncRequest {
            title: "handbook.md".into(),
            text: doc_v1.clone(),
            source_uri: "/vault/handbook.md".into(),
            moved_from_uri: None,
            workspace_id: Some("personal".into()),
            owner: Some("owner@local".into()),
            modified_at: Some("2026-11-19T01:00:00Z".into()),
            metadata: Map::new(),
            table_chunks: Vec::new(),
            parts: Default::default(),
        },
        &contract,
        &mut counting_embed,
    )
    .expect("v1 sync");
    assert!(r1.total_chunks >= 3);
    assert_eq!(r1.reused_chunks, 0);
    assert_eq!(r1.reembedded_chunks, r1.total_chunks);
    let initial_embeds = embedded_items.load(Ordering::SeqCst);
    assert_eq!(initial_embeds, 1 + r1.total_chunks);

    let r_dup = sync_document_incremental(
        &writer,
        &IncrementalSyncRequest {
            title: "handbook.md".into(),
            text: doc_v1,
            source_uri: "/vault/handbook.md".into(),
            moved_from_uri: None,
            workspace_id: Some("personal".into()),
            owner: Some("owner@local".into()),
            modified_at: Some("2026-11-19T01:05:00Z".into()),
            metadata: Map::new(),
            table_chunks: Vec::new(),
            parts: Default::default(),
        },
        &contract,
        &mut counting_embed,
    )
    .expect("dup sync");
    assert!(r_dup.duplicate);
    assert_eq!(r_dup.embedder_calls, 0);
    assert_eq!(embedded_items.load(Ordering::SeqCst), initial_embeds);

    let p3_new = format!(
        "# Sec 3\n{}",
        "Delta modern incremental watcher. ".repeat(25)
    );
    let doc_v2 = format!("{p1}\n\n{p2}\n\n{p3_new}");
    let r2 = sync_document_incremental(
        &writer,
        &IncrementalSyncRequest {
            title: "handbook.md".into(),
            text: doc_v2.clone(),
            source_uri: "/vault/handbook.md".into(),
            moved_from_uri: None,
            workspace_id: Some("personal".into()),
            owner: Some("owner@local".into()),
            modified_at: Some("2026-11-19T02:00:00Z".into()),
            metadata: Map::new(),
            table_chunks: Vec::new(),
            parts: Default::default(),
        },
        &contract,
        &mut counting_embed,
    )
    .expect("v2 sync");
    assert!(
        r2.reused_chunks >= 2,
        "unchanged chunks must reuse cached vectors: {r2:?}"
    );
    assert_eq!(r2.reembedded_chunks, 1);
    assert_eq!(r2.removed_chunks, 1);
    assert_eq!(r2.previous_node_id.as_deref(), Some(r1.node_id.as_str()));

    let leaked_obsolete: i64 = writer
        .store()
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM chunks WHERE text LIKE '%obsolete legacy note%'",
                [],
                |r| r.get(0),
            )?)
        })
        .expect("query obsolete");
    assert_eq!(leaked_obsolete, 0);

    let r_move = sync_document_incremental(
        &writer,
        &IncrementalSyncRequest {
            title: "handbook.md".into(),
            text: doc_v2,
            source_uri: "/vault/archive/handbook.md".into(),
            moved_from_uri: Some("/vault/handbook.md".into()),
            workspace_id: Some("personal".into()),
            owner: Some("owner@local".into()),
            modified_at: Some("2026-11-19T03:00:00Z".into()),
            metadata: Map::new(),
            table_chunks: Vec::new(),
            parts: Default::default(),
        },
        &contract,
        &mut counting_embed,
    )
    .expect("move sync");
    assert_eq!(r_move.reused_chunks, r_move.total_chunks);
    assert_eq!(r_move.reembedded_chunks, 0);
    assert_eq!(r_move.moved_from_uri.as_deref(), Some("/vault/handbook.md"));

    let deleted = reconcile_deleted_uris(
        &writer,
        &["/vault/archive/handbook.md".to_string()],
        Some("owner@local"),
        Some("personal"),
    )
    .expect("reconcile delete");
    assert_eq!(deleted, 1);
}

#[cfg(test)]
mod ownership_tests {
    use std::sync::Arc;

    use lattice_base::store::Store;

    use super::*;

    #[test]
    fn another_owners_sync_or_delete_of_the_same_path_leaves_the_document_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(Store::open(&dir.path().join("knowledge_graph.sqlite")).expect("db"));
        let writer = GraphWriter::open(store, dir.path().join("blobs")).expect("writer");
        let contract = LocalEmbeddingModel::new(384).contract();
        let sync = |owner: &str, text: &str| {
            sync_document_incremental(
                &writer,
                &IncrementalSyncRequest {
                    title: "plan.md".into(),
                    text: text.into(),
                    source_uri: "/vault/plan.md".into(),
                    moved_from_uri: None,
                    workspace_id: None,
                    owner: Some(owner.into()),
                    modified_at: None,
                    metadata: Map::new(),
                    table_chunks: Vec::new(),
                    parts: Default::default(),
                },
                &contract,
                |texts| Ok(texts.iter().map(|_| vec![0.5; 384]).collect()),
            )
            .expect("sync")
        };
        let chunks = |id: &str| -> i64 {
            writer
                .store()
                .with_read_conn(|conn| {
                    Ok(conn.query_row(
                        "SELECT COUNT(*) FROM chunks WHERE source_node = ?1",
                        [id],
                        |row| row.get(0),
                    )?)
                })
                .expect("count")
        };
        let first = sync("a@x", "port is one");
        let second = sync("b@x", "port is two");
        assert_eq!(second.previous_node_id, None);
        assert_eq!(second.purged_chunks, 0);
        assert_eq!(chunks(&first.node_id), 1);

        let removed =
            reconcile_deleted_uris(&writer, &["/vault/plan.md".to_string()], Some("b@x"), None)
                .expect("delete");
        assert_eq!(removed, 1);
        assert_eq!(chunks(&first.node_id), 1);
        assert_eq!(chunks(&second.node_id), 0);
    }
}

#[test]
fn a_corrected_korean_cell_survives_interruption_move_and_replay() {
    let dir = tempfile::tempdir().expect("workspace");
    let open = || {
        GraphWriter::open(
            Arc::new(Store::open(&dir.path().join("brain.sqlite")).expect("db")),
            dir.path().join("blobs"),
        )
        .expect("writer")
    };
    let model = LocalEmbeddingModel::new(384);
    let contract = model.contract();
    let embed = |texts: &[String]| Ok(texts.iter().map(|text| model.embed(text)).collect());
    let mut request = IncrementalSyncRequest {
        title: "quote.md".into(),
        source_uri: "/vault/quote.md".into(),
        text: format!(
            "# 계약\n{}\n\n# 견적\n| 품목 | 금액 |\n|---|---|\n| 설치비 | 1200 |\n\n# 조건\n{}",
            "거래처별 계약 내용입니다. ".repeat(60),
            "정산은 분기별로 처리합니다. ".repeat(60)
        ),
        moved_from_uri: None,
        workspace_id: Some("personal".into()),
        owner: Some("owner@local".into()),
        modified_at: None,
        metadata: Map::new(),
        table_chunks: Vec::new(),
        parts: Default::default(),
    };
    let writer = open();
    let first = sync_document_incremental(&writer, &request, &contract, embed).expect("initial");
    request.text = request.text.replace("1200", "1080");
    assert!(
        sync_document_incremental(&writer, &request, &contract, |_| Err("interrupted".into()))
            .is_err()
    );
    drop(writer);
    let writer = open();
    let resumed = sync_document_incremental(&writer, &request, &contract, embed).expect("resume");
    assert_eq!(resumed.previous_node_id.as_ref(), Some(&first.node_id));
    assert!(resumed.reused_chunks > 0);
    assert_eq!(resumed.reembedded_chunks, 1);
    request.moved_from_uri = Some(std::mem::replace(
        &mut request.source_uri,
        "/vault/final.md".into(),
    ));
    let moved = sync_document_incremental(&writer, &request, &contract, embed).expect("move");
    assert_eq!(moved.reembedded_chunks, 0);
    request.moved_from_uri = None;
    let replay = sync_document_incremental(&writer, &request, &contract, |_| {
        Err("unexpected embedding".into())
    })
    .expect("replay");
    assert!(replay.duplicate);
    assert_eq!(replay.node_id, moved.node_id);
}

#[test]
fn retry_table_shrink_retires_removed_rows_without_changing_the_body() {
    let dir = tempfile::tempdir().unwrap();
    let writer = GraphWriter::open(
        Arc::new(Store::open(&dir.path().join("brain.sqlite")).unwrap()),
        dir.path().join("blobs"),
    )
    .unwrap();
    let model = LocalEmbeddingModel::new(384);
    let mut req = IncrementalSyncRequest {
        title: "budget.csv".into(),
        source_uri: "/vault/budget.csv".into(),
        text: "constant description".into(),
        owner: Some("alex".into()),
        workspace_id: None,
        moved_from_uri: None,
        modified_at: None,
        metadata: Map::new(),
        table_chunks: ["cobaltrow", "violetrow"]
            .into_iter()
            .map(|text| ChunkPiece {
                text: text.into(),
                fields: Map::new(),
                embedding: None,
            })
            .collect(),
        parts: Default::default(),
    };
    let sync = |req: &IncrementalSyncRequest| {
        sync_document_incremental(&writer, req, &model.contract(), |texts| {
            Ok(texts.iter().map(|s| model.embed(s)).collect())
        })
        .unwrap()
    };
    sync(&req);
    for _ in 0..2 {
        let removed = req.table_chunks.pop().unwrap();
        let receipt = sync(&req);
        assert_eq!(receipt.removed_chunks, 1);
        assert_eq!(receipt.purged_chunks, 1);
        let found = writer
            .store()
            .with_read_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM chunks WHERE text LIKE ?1",
                    [format!("%{}%", removed.text)],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .unwrap();
        assert_eq!(found, 0);
        assert!(sync(&req).duplicate);
    }
    let first = sync(&req);
    req.owner = Some("other".into());
    let other = sync(&req);
    assert!(other.previous_node_id.is_none());
    assert_ne!(other.node_id, first.node_id);
    assert!(sync(&req).duplicate);
}
