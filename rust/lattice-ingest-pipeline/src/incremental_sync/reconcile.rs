use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::{GraphWriter, RevisionReplace};
use lattice_store_api::graph::{IngestContentRequest, IngestionRecord, SuppliedVector};
use rusqlite::params;
use serde_json::{json, Map, Value};

use super::{NOTE_SOURCE_TYPE, PIPELINE_NAME};
use crate::sections;

use super::diff::PriorRevision;
use super::{
    IncrementalSyncPlan, IncrementalSyncReceipt, IncrementalSyncRequest, DOCUMENT_VERSION_FIELD,
};

pub fn commit_incremental_sync(
    writer: &GraphWriter,
    mut plan: IncrementalSyncPlan,
    contract: &EmbeddingIndexContract,
    computed_vectors: Option<Vec<Vec<f64>>>,
) -> Result<IncrementalSyncReceipt, CoreError> {
    if let Some(receipt) = plan.duplicate_receipt {
        return Ok(receipt);
    }

    let mut embedder_calls = 0usize;
    let embedded_text_count = plan.batch_inputs.len();
    if !plan.batch_inputs.is_empty() {
        let computed = computed_vectors.ok_or_else(|| {
            CoreError::InvalidRequest(format!(
                "incremental commit requires {} computed vectors",
                plan.batch_inputs.len()
            ))
        })?;
        embedder_calls = 1;
        if computed.len() != plan.batch_inputs.len() {
            return Err(CoreError::InvalidRequest(format!(
                "incremental embedder returned {} vectors for {} inputs",
                computed.len(),
                plan.batch_inputs.len()
            )));
        }
        let mut iter = computed.into_iter();
        if plan.need_doc_embed {
            if let Some(vec) = iter.next() {
                plan.doc_embedding = Some(SuppliedVector {
                    values: vec,
                    model_id: contract.model_id.clone(),
                    dim: contract.dimension,
                });
            }
        }
        for idx in &plan.missing_chunk_indices {
            if let Some(vec) = iter.next() {
                plan.chunks[*idx].embedding = Some(SuppliedVector {
                    values: vec,
                    model_id: contract.model_id.clone(),
                    dim: contract.dimension,
                });
            }
        }
    }

    let req = &plan.req;
    let chunks = &plan.chunks;
    let doc_embedding = &plan.doc_embedding;
    let reused_chunks = plan.reused_chunks;
    let missing_chunk_indices = &plan.missing_chunk_indices;
    let new_hash_set = &plan.new_hash_set;
    let prior = plan.prior;

    let content_hash = sha256_text(&format!(
        "{NOTE_SOURCE_TYPE}|{}|{}",
        req.source_uri, req.text
    ));
    let document_version = match &prior {
        None => 1,
        Some(prev) if prev_matches_content(prev, req, &content_hash) => prev.document_version,
        Some(prev) => prev.document_version + 1,
    };

    let mut meta = req.metadata.clone();
    if let Some(moved) = &req.moved_from_uri {
        meta.insert("moved_from_uri".into(), json!(moved));
    }
    meta.insert("incremental_reused_chunks".into(), json!(reused_chunks));
    meta.insert(
        "incremental_reembedded_chunks".into(),
        json!(missing_chunk_indices.len()),
    );
    meta.insert(DOCUMENT_VERSION_FIELD.into(), json!(document_version));
    meta.insert("parent_chunks".into(), json!(plan.parents.len()));

    let ingest_req = IngestContentRequest {
        source_type: NOTE_SOURCE_TYPE.into(),
        title: req.title.clone(),
        text: req.text.clone(),
        source_uri: Some(req.source_uri.clone()),
        owner: req.owner.clone(),
        workspace_id: req.workspace_id.clone(),
        modified_at: req.modified_at.clone(),
        metadata: meta.clone(),
        node_type: Some("Document".into()),
        chunks: chunks.clone(),
        parents: plan.parents.clone(),
        embedding: doc_embedding.clone(),
        ..Default::default()
    };

    let recorded_at = req
        .modified_at
        .clone()
        .filter(|at| !at.trim().is_empty())
        .unwrap_or_else(|| writer.clock().now_iso());
    let revision = writer.replace_document_revision(
        &ingest_req,
        &RevisionReplace {
            prior_node_id: prior.as_ref().map(|prev| prev.node_id.clone()),
            subject: req.title.clone(),
            recorded_at,
        },
    )?;
    let purged_chunks = revision.purged_chunks;
    let outcome = revision.ingest;
    let overlay = sections::build_overlay(
        chunks,
        &outcome.chunk_ids,
        &outcome.node_id,
        sections::OverlayScope::new(req.owner.as_deref(), req.workspace_id.as_deref())
            .with_visibility(ingest_req.visibility.as_deref()),
    );
    let linked = !overlay.is_empty();
    if linked {
        sections::commit_overlay(writer, overlay.nodes, overlay.edges)?;
    }

    crate::parts::store(
        writer,
        &outcome.node_id,
        &req.title,
        &req.text,
        &req.parts,
        sections::OverlayScope::new(req.owner.as_deref(), req.workspace_id.as_deref())
            .with_visibility(ingest_req.visibility.as_deref()),
    )?;

    let mut supplied_pairs: Vec<(String, SuppliedVector)> = Vec::new();
    if let Some(dv) = &doc_embedding {
        supplied_pairs.push((outcome.node_id.clone(), dv.clone()));
    }
    for (chunk_id, piece) in outcome.chunk_ids.iter().zip(chunks.iter()) {
        if let Some(cv) = &piece.embedding {
            supplied_pairs.push((chunk_id.clone(), cv.clone()));
        }
    }
    let _ = writer.write_vectors_with(&outcome.node_id, &supplied_pairs);

    let mut removed_chunks = 0usize;
    let mut previous_node_id = None;
    let mut resolved_move = None;

    if let Some(prev) = prior {
        previous_node_id = Some(prev.node_id.clone());
        if prev.source_uri != req.source_uri {
            resolved_move = Some(prev.source_uri.clone());
        }
        removed_chunks = prev.chunk_hashes.difference(new_hash_set).count();
    }

    let _ = writer.record_ingestion(&IngestionRecord {
        node_id: outcome.node_id.clone(),
        source_type: NOTE_SOURCE_TYPE.into(),
        pipeline: PIPELINE_NAME.into(),
        source_uri: Some(req.source_uri.clone()),
        content_hash: outcome.content_hash.clone(),
        title: Some(req.title.clone()),
        owner: req.owner.clone(),
        workspace_id: req.workspace_id.clone(),
        captured_at: outcome.captured_at.clone(),
        modified_at: req.modified_at.clone(),
        embedded: true,
        linked,
        duplicate: outcome.duplicate,
        agent_used: None,
        chunk_count: outcome.chunk_count as i64,
        permissions: Map::new(),
        metadata: meta,
    });

    Ok(IncrementalSyncReceipt {
        node_id: outcome.node_id,
        previous_node_id,
        moved_from_uri: resolved_move,
        total_chunks: chunks.len(),
        reused_chunks,
        reembedded_chunks: missing_chunk_indices.len(),
        removed_chunks,
        embedder_calls,
        embedded_text_count,
        duplicate: outcome.duplicate,
        document_version,
        purged_chunks,
    })
}

pub fn reconcile_deleted_uris(
    writer: &GraphWriter,
    deleted_uris: &[String],
    owner: Option<&str>,
    workspace_id: Option<&str>,
) -> Result<usize, CoreError> {
    let target_ws = workspace_id
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .unwrap_or("legacy-global");
    let mut removed_docs = 0usize;
    for uri in deleted_uris {
        let ids: Vec<String> = writer.store().with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, metadata_json FROM nodes
                 WHERE type = 'Document'
                   AND COALESCE(json_extract(metadata_json, '$.source_uri'), '') = ?1",
            )?;
            let rows = stmt.query_map(params![uri], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut matched = Vec::new();
            for row in rows {
                let (id, meta_raw) = row?;
                let meta: Value = serde_json::from_str(&meta_raw).unwrap_or_else(|_| json!({}));
                let ws = meta
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .filter(|w| !w.is_empty())
                    .unwrap_or("legacy-global");
                let held = meta
                    .get("owner")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if ws == target_ws && held == owner.unwrap_or_default() {
                    matched.push(id);
                }
            }
            Ok(matched)
        })?;
        for id in ids {
            let res = writer.delete_document_tree(&id)?;
            if res.get("status").and_then(Value::as_str) == Some("ok") {
                removed_docs += 1;
            }
        }
    }
    Ok(removed_docs)
}

fn prev_matches_content(
    prev: &PriorRevision,
    req: &IncrementalSyncRequest,
    content_hash: &str,
) -> bool {
    let ws_scope = req
        .workspace_id
        .as_deref()
        .filter(|w| !w.is_empty())
        .unwrap_or("legacy-global");
    let expected = format!(
        "webdoc:{}",
        &sha256_text(&format!("{ws_scope}|{content_hash}"))[..24]
    );
    prev.node_id == expected
}
