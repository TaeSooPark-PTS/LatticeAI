use std::collections::{BTreeMap, BTreeSet};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_base::pytext::clean_text;
use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::chunk_parents::chunk_index_text_json;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_store_api::graph::{ChunkParentPiece, ChunkPiece, SuppliedVector};
use rusqlite::params;
use serde_json::{json, Value};

use super::NOTE_SOURCE_TYPE;
use crate::chunk_pieces::{chunk_set_for, embedding_inputs};

use super::{IncrementalSyncReceipt, IncrementalSyncRequest, DOCUMENT_VERSION_FIELD};

fn index_hash(text: &str, metadata_json: Option<&str>) -> Option<String> {
    let cleaned = clean_text(&chunk_index_text_json(text, metadata_json));
    (!cleaned.is_empty()).then(|| sha256_text(&cleaned))
}

#[derive(Debug)]
pub(super) struct PriorRevision {
    pub(super) node_id: String,
    pub(super) content_hash: String,
    pub(super) source_uri: String,
    pub(super) chunk_hashes: BTreeSet<String>,
    pub(super) cached_vectors: BTreeMap<String, Vec<f64>>,
    pub(super) doc_vector: Option<(String, Vec<f64>)>,
    pub(super) document_version: i64,
}

fn find_active_prior_revision(
    writer: &GraphWriter,
    source_uri: &str,
    moved_from_uri: Option<&str>,
    workspace_id: Option<&str>,
    owner: Option<&str>,
    contract: &EmbeddingIndexContract,
) -> Result<Option<PriorRevision>, CoreError> {
    let target_ws = workspace_id
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .unwrap_or("legacy-global")
        .to_string();
    let candidate_uris: Vec<String> = {
        let mut uris = vec![source_uri.to_string()];
        if let Some(prev_uri) = moved_from_uri.map(str::trim).filter(|u| !u.is_empty()) {
            if prev_uri != source_uri {
                uris.push(prev_uri.to_string());
            }
        }
        uris
    };

    writer.store().with_read_conn(|conn| {
        let mut chosen = None;
        for uri in &candidate_uris {
            let mut stmt = conn.prepare(
                "SELECT id, metadata_json FROM nodes
                 WHERE type = 'Document'
                   AND COALESCE(json_extract(metadata_json, '$.source_uri'), '') = ?1
                   AND json_extract(metadata_json, '$.superseded_by') IS NULL
                 ORDER BY updated_at DESC, id DESC",
            )?;
            let rows = stmt.query_map(params![uri], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, meta_raw) = row?;
                let meta: Value = serde_json::from_str(&meta_raw).unwrap_or_else(|_| json!({}));
                let row_ws = meta
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .filter(|w| !w.is_empty())
                    .unwrap_or("legacy-global");
                let foreign = meta
                    .get("owner")
                    .and_then(Value::as_str)
                    .is_some_and(|held| !held.is_empty() && Some(held) != owner);
                if row_ws == target_ws && !foreign {
                    let version = meta
                        .get(DOCUMENT_VERSION_FIELD)
                        .and_then(Value::as_i64)
                        .filter(|v| *v > 0)
                        .unwrap_or(1);
                    chosen = Some((
                        id,
                        uri.clone(),
                        version,
                        meta["content_hash"].as_str().unwrap_or_default().to_owned(),
                    ));
                    break;
                }
            }
            if chosen.is_some() {
                break;
            }
        }

        let Some((prev_id, prev_uri, document_version, content_hash)) = chosen else {
            return Ok(None);
        };

        let decoder = LocalEmbeddingModel::new(contract.dimension);
        let mut chunk_hashes = BTreeSet::new();
        {
            let mut c_stmt =
                conn.prepare("SELECT text, metadata_json FROM chunks WHERE source_node = ?1")?;
            let rows = c_stmt.query_map(params![prev_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            for row in rows {
                let (text, metadata_json) = row?;
                if let Some(hash) = index_hash(&text, metadata_json.as_deref()) {
                    chunk_hashes.insert(hash);
                }
            }
        }

        let mut cached_vectors = BTreeMap::new();
        {
            let mut v_stmt = conn.prepare(
                "SELECT v.text_hash, v.embedding
                 FROM vector_embeddings v
                 JOIN chunks c ON c.id = v.item_id
                 WHERE c.source_node = ?1
                   AND v.embedding_model = ?2
                   AND v.embedding_dim = ?3",
            )?;
            let rows = v_stmt.query_map(
                params![prev_id, contract.model_id, contract.dimension as i64],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )?;
            for row in rows {
                let (hash, blob) = row?;
                let decoded = decoder.decode(&blob, Some(contract.dimension));
                if decoded.len() == contract.dimension {
                    cached_vectors.insert(hash, decoded);
                }
            }
        }

        let doc_vector = conn
            .query_row(
                "SELECT text_hash, embedding FROM vector_embeddings
                 WHERE item_id = ?1 AND embedding_model = ?2 AND embedding_dim = ?3",
                params![prev_id, contract.model_id, contract.dimension as i64],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .ok()
            .and_then(|(hash, blob)| {
                let decoded = decoder.decode(&blob, Some(contract.dimension));
                (decoded.len() == contract.dimension).then_some((hash, decoded))
            });

        Ok(Some(PriorRevision {
            node_id: prev_id,
            content_hash,
            source_uri: prev_uri,
            chunk_hashes,
            cached_vectors,
            doc_vector,
            document_version,
        }))
    })
}

#[derive(Debug)]
pub struct IncrementalSyncPlan {
    pub(super) req: IncrementalSyncRequest,
    pub(super) prior: Option<PriorRevision>,
    pub(super) chunks: Vec<ChunkPiece>,
    pub(super) parents: Vec<ChunkParentPiece>,
    pub(super) new_hash_set: BTreeSet<String>,
    pub(super) reused_chunks: usize,
    pub(super) missing_chunk_indices: Vec<usize>,
    pub(super) need_doc_embed: bool,
    pub(super) doc_embedding: Option<SuppliedVector>,
    pub(super) batch_inputs: Vec<String>,
    pub(super) duplicate_receipt: Option<IncrementalSyncReceipt>,
}

impl IncrementalSyncPlan {
    pub fn texts_to_embed(&self) -> &[String] {
        &self.batch_inputs
    }

    pub fn is_duplicate(&self) -> bool {
        self.duplicate_receipt.is_some()
    }
}

pub fn plan_incremental_sync(
    writer: &GraphWriter,
    req: &IncrementalSyncRequest,
    contract: &EmbeddingIndexContract,
) -> Result<IncrementalSyncPlan, CoreError> {
    let cleaned_body = clean_text(&req.text);
    if cleaned_body.is_empty() {
        return Err(CoreError::InvalidRequest(
            "incremental sync requires non-empty document text".into(),
        ));
    }

    let prior = find_active_prior_revision(
        writer,
        &req.source_uri,
        req.moved_from_uri.as_deref(),
        req.workspace_id.as_deref(),
        req.owner.as_deref(),
        contract,
    )?;

    let chunk_set = chunk_set_for(&req.text, &req.title, "", &req.title);
    let parents = chunk_set.parents;
    let mut chunks: Vec<ChunkPiece> = chunk_set.children;
    chunks.extend(req.table_chunks.iter().cloned());
    let index_texts = embedding_inputs(&chunks);
    let new_hashes: Vec<String> = index_texts
        .iter()
        .map(|text| sha256_text(&clean_text(text)))
        .collect();
    let new_hash_set: BTreeSet<String> = new_hashes.iter().cloned().collect();

    let content_hash = sha256_text(&format!(
        "{NOTE_SOURCE_TYPE}|{}|{}",
        req.source_uri, req.text
    ));
    if let Some(prev) = &prior {
        if prev.content_hash == content_hash
            && new_hash_set == prev.chunk_hashes
            && prev.source_uri == req.source_uri
            && prev.doc_vector.is_some()
            && new_hashes
                .iter()
                .all(|h| prev.cached_vectors.contains_key(h))
        {
            let receipt = IncrementalSyncReceipt {
                node_id: prev.node_id.clone(),
                previous_node_id: Some(prev.node_id.clone()),
                moved_from_uri: None,
                total_chunks: chunks.len(),
                reused_chunks: chunks.len(),
                reembedded_chunks: 0,
                removed_chunks: 0,
                embedder_calls: 0,
                embedded_text_count: 0,
                duplicate: true,
                document_version: prev.document_version,
                purged_chunks: 0,
            };
            return Ok(IncrementalSyncPlan {
                req: req.clone(),
                prior,
                chunks,
                parents,
                new_hash_set,
                reused_chunks: receipt.reused_chunks,
                missing_chunk_indices: Vec::new(),
                need_doc_embed: false,
                doc_embedding: None,
                batch_inputs: Vec::new(),
                duplicate_receipt: Some(receipt),
            });
        }
    }

    let mut reused_chunks = 0usize;
    let mut missing_chunk_indices: Vec<usize> = Vec::new();
    let mut batch_inputs: Vec<String> = Vec::new();

    let summary_probe = format!("{}\n{}", clean_text(&req.title), cleaned_body);
    let summary_probe_hash = sha256_text(&summary_probe);
    let reused_doc_vec = prior.as_ref().and_then(|prev| {
        prev.doc_vector.as_ref().and_then(|(h, vec)| {
            let same_title_move = prev.source_uri != req.source_uri
                && new_hash_set == prev.chunk_hashes
                && std::path::Path::new(&prev.source_uri).file_name()
                    == std::path::Path::new(&req.source_uri).file_name();
            if h == &summary_probe_hash || same_title_move {
                Some(SuppliedVector {
                    values: vec.clone(),
                    model_id: contract.model_id.clone(),
                    dim: contract.dimension,
                })
            } else {
                None
            }
        })
    });

    let need_doc_embed = reused_doc_vec.is_none();
    if need_doc_embed {
        batch_inputs.push(format!("{}\n{}", req.title, req.text));
    }

    for (idx, piece) in chunks.iter_mut().enumerate() {
        let h = &new_hashes[idx];
        if let Some(cached) = prior.as_ref().and_then(|p| p.cached_vectors.get(h)) {
            piece.embedding = Some(SuppliedVector {
                values: cached.clone(),
                model_id: contract.model_id.clone(),
                dim: contract.dimension,
            });
            reused_chunks += 1;
        } else {
            missing_chunk_indices.push(idx);
            batch_inputs.push(index_texts[idx].clone());
        }
    }

    Ok(IncrementalSyncPlan {
        req: req.clone(),
        prior,
        chunks,
        parents,
        new_hash_set,
        reused_chunks,
        missing_chunk_indices,
        need_doc_embed,
        doc_embedding: reused_doc_vec,
        batch_inputs,
        duplicate_receipt: None,
    })
}
