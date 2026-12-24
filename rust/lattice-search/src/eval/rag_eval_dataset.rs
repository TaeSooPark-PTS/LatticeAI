use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::schema::bootstrap;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::bm25::{
    hybrid_bm25_vector_graph_search, GraphRagConfig, GraphRagOptions, QueryVectorOverride,
};
use crate::eval::rag_eval::{ndcg_at_k, recall_at_k};
use crate::eval::rag_eval_grounded::{EvalExecutionMode, EvalModelStatus, EvalRunMetadata};
use crate::service::Scope;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RagEvalDatasetDocument {
    pub doc_id: String,
    pub workspace_id: String,
    pub title: String,
    pub text: String,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub superseded_by: Option<String>,
    pub source_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RagEvalDatasetQuery {
    pub id: String,
    pub category: String,
    pub workspace_id: String,
    pub as_of: Option<String>,
    pub query: String,
    pub expected_key_claims: Vec<String>,
    pub supporting_span_doc_ids: Vec<String>,
    pub acceptable_alternatives: Vec<String>,
    pub forbidden_or_trap_doc_ids: Vec<String>,
    pub expect_abstain: bool,
    pub abstention_condition: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionedRagDataset {
    pub dataset_version: String,
    pub schema_version: String,
    pub total_documents: usize,
    pub total_queries: usize,
    pub categories: Vec<String>,
    pub documents: Vec<RagEvalDatasetDocument>,
    pub queries: Vec<RagEvalDatasetQuery>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveModelTarget {
    pub model_id: String,
    pub model_version: String,
    pub provider: String,
    pub execution_location: String,
    pub endpoint_url: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionedDatasetEvalReport {
    pub metadata: EvalRunMetadata,
    pub total_queries: usize,
    pub answerable_queries: usize,
    pub workspace_boundary_queries: usize,
    pub workspace_boundary_leaks: usize,
    pub workspace_boundary_compliance: f64,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    pub mrr: f64,
    pub ndcg_at_10: f64,
    pub superseded_exclusion_rate: f64,
    pub duplication_rate: f64,
    pub category_counts: BTreeMap<String, usize>,
    pub live_model_status: EvalModelStatus,
    pub live_model_note: String,
}

pub fn load_versioned_dataset(path: &Path) -> Result<VersionedRagDataset, CoreError> {
    let raw = std::fs::read_to_string(path).map_err(|e| CoreError::Io(e.to_string()))?;
    let ds: VersionedRagDataset =
        serde_json::from_str(&raw).map_err(|e| CoreError::InvalidRequest(e.to_string()))?;
    if ds.queries.len() != ds.total_queries {
        return Err(CoreError::InvalidRequest(format!(
            "dataset query count mismatch: header={} actual={}",
            ds.total_queries,
            ds.queries.len()
        )));
    }
    Ok(ds)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatedAtMode {
    Constant,
    ValidFrom,
}

pub const SEED_STAMP: &str = "2026-04-01T00:00:00";

fn updated_at_for(doc: &RagEvalDatasetDocument, mode: UpdatedAtMode) -> String {
    match (mode, doc.valid_from.as_deref()) {
        (UpdatedAtMode::ValidFrom, Some(valid_from)) if !valid_from.trim().is_empty() => {
            valid_from.trim().trim_end_matches('Z').to_string()
        }
        _ => SEED_STAMP.to_string(),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvalEmbeddings {
    pub model_id: String,
    pub documents: BTreeMap<String, Vec<f64>>,
    pub queries: BTreeMap<String, Vec<f64>>,
}

fn missing_vector(kind: &str, id: &str) -> CoreError {
    CoreError::InvalidRequest(format!("eval embeddings carry no {kind} vector for {id}"))
}

impl EvalEmbeddings {
    pub fn validate(&self) -> Result<usize, CoreError> {
        let dimension = self.documents.values().next().map_or(0, Vec::len);
        if self.model_id.trim().is_empty()
            || dimension == 0
            || self
                .documents
                .values()
                .chain(self.queries.values())
                .any(|row| {
                    row.len() != dimension
                        || row.iter().any(|v| !(*v as f32).is_finite())
                        || row.iter().all(|v| *v as f32 == 0.)
                })
        {
            return Err(CoreError::InvalidRequest(
                "invalid eval model, dimension or vector".into(),
            ));
        }
        Ok(dimension)
    }

    pub fn document(&self, id: &str) -> Result<&Vec<f64>, CoreError> {
        self.documents
            .get(id)
            .ok_or_else(|| missing_vector("document", id))
    }

    pub fn query(&self, id: &str) -> Result<&Vec<f64>, CoreError> {
        self.queries
            .get(id)
            .ok_or_else(|| missing_vector("query", id))
    }
}

fn document_metadata(doc: &RagEvalDatasetDocument) -> serde_json::Map<String, serde_json::Value> {
    let mut meta = serde_json::Map::new();
    meta.insert("workspace_id".into(), doc.workspace_id.clone().into());
    meta.insert("source_uri".into(), doc.source_uri.clone().into());
    meta.insert("valid_from".into(), doc.valid_from.clone().into());
    meta.insert("valid_to".into(), doc.valid_to.clone().into());
    meta.insert("superseded_by".into(), doc.superseded_by.clone().into());
    meta
}

pub fn eval_passage_text(doc: &RagEvalDatasetDocument) -> String {
    crate::state::kg::vector_text_for_node(&doc.title, &doc.text, &document_metadata(doc))
}

pub fn seed_versioned_dataset(
    dataset: &VersionedRagDataset,
    embedder: &LocalEmbeddingModel,
    mode: UpdatedAtMode,
) -> Result<Connection, CoreError> {
    seed_versioned_dataset_with(dataset, embedder, mode, None)
}

pub fn seed_versioned_dataset_with(
    dataset: &VersionedRagDataset,
    embedder: &LocalEmbeddingModel,
    mode: UpdatedAtMode,
    precomputed: Option<&EvalEmbeddings>,
) -> Result<Connection, CoreError> {
    if let Some(vectors) = precomputed {
        vectors.validate()?;
    }
    let mut conn = Connection::open_in_memory()?;
    {
        let tx = conn.transaction()?;
        bootstrap(&tx, SEED_STAMP)?;
        tx.commit()?;
    }
    let model_name = precomputed.map_or_else(
        || embedder.model_id().to_string(),
        |vectors| vectors.model_id.clone(),
    );
    for doc in &dataset.documents {
        let stamp = updated_at_for(doc, mode);
        let meta = serde_json::Value::Object(document_metadata(doc)).to_string();
        conn.execute(
            "INSERT INTO nodes(id, type, title, summary, raw_json, metadata_json, created_at, updated_at)
             VALUES (?1, 'Document', ?2, ?3, '{}', ?4, ?5, ?5)",
            params![doc.doc_id, doc.title, doc.text, meta, stamp],
        )?;
        conn.execute(
            "INSERT INTO nodes_v2(id, type, label, summary, attrs, workspace_id, superseded_by, valid_from, valid_to, importance_score, created_at, updated_at)
             VALUES (?1, 'Document', ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0.8, ?9, ?9)",
            params![
                doc.doc_id,
                doc.title,
                doc.text,
                meta,
                doc.workspace_id,
                doc.superseded_by,
                doc.valid_from,
                doc.valid_to,
                stamp,
            ],
        )?;
        let values = match precomputed {
            Some(vectors) => vectors.document(&doc.doc_id)?.clone(),
            None => embedder.embed(&eval_passage_text(doc)),
        };
        let dim = values.len() as i64;
        let mut blob = Vec::with_capacity(values.len() * 4);
        for v in values {
            blob.extend_from_slice(&(v as f32).to_le_bytes());
        }
        conn.execute(
            "INSERT INTO vector_embeddings(item_id, item_type, source_node, text_hash, embedding, embedding_dim, embedding_model, metadata_json, indexed_at)
             VALUES (?1, 'node', ?1, 'h', ?2, ?3, ?4, '{}', ?5)",
            params![doc.doc_id, blob, dim, model_name, SEED_STAMP],
        )?;
    }
    Ok(conn)
}

pub fn evaluate_versioned_dataset_retrieval(
    dataset: &VersionedRagDataset,
    live_target: Option<&LiveModelTarget>,
) -> Result<VersionedDatasetEvalReport, CoreError> {
    evaluate_versioned_dataset_retrieval_with_embeddings(dataset, live_target, None)
}

/// Evaluates retrieval over a versioned dataset using either neural `precomputed` embeddings or the local hash fallback.
pub fn evaluate_versioned_dataset_retrieval_with_embeddings(
    dataset: &VersionedRagDataset,
    live_target: Option<&LiveModelTarget>,
    precomputed: Option<&EvalEmbeddings>,
) -> Result<VersionedDatasetEvalReport, CoreError> {
    let embedder = LocalEmbeddingModel::new(384);
    let is_hash = precomputed.is_none();
    let model_name = precomputed.map_or_else(
        || embedder.model_id().to_string(),
        |vectors| vectors.model_id.clone(),
    );
    let embedding_version = if let Some(vectors) = precomputed {
        let dim = vectors.documents.values().next().map_or(0, Vec::len);
        format!("{dim}d-neural-v1")
    } else {
        "384d-hash-v1".to_string()
    };
    let conn =
        seed_versioned_dataset_with(dataset, &embedder, UpdatedAtMode::Constant, precomputed)?;

    let mut cat_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut answerable_n = 0usize;
    let mut ws_boundary_n = 0usize;
    let mut ws_boundary_leaks = 0usize;
    let mut r5_sum = 0.0;
    let mut r10_sum = 0.0;
    let mut mrr_sum = 0.0;
    let mut ndcg_sum = 0.0;
    let mut trap_total = 0usize;
    let mut trap_excluded = 0usize;
    let mut dup_sum = 0.0;

    for q in &dataset.queries {
        *cat_counts.entry(q.category.clone()).or_insert(0) += 1;
        let qvec = match precomputed {
            Some(vectors) => vectors.query(&q.id)?.clone(),
            None => embedder.embed(&q.query),
        };
        let include_historical = q.as_of.is_some();
        let opts = GraphRagOptions {
            limit: 10,
            scope: Scope::for_workspace(&q.workspace_id),
            include_historical,
            graph_config: GraphRagConfig::default(),
            query_embedding: Some(QueryVectorOverride {
                model_id: model_name.clone(),
                vector: qvec,
                is_hash_fallback: is_hash,
                fresh: Vec::new(),
            }),
            ..GraphRagOptions::default()
        };
        let res = hybrid_bm25_vector_graph_search(&conn, &embedder, &q.query, &opts)?;
        let hit_ids: Vec<String> = res
            .get("matches")
            .or_else(|| res.get("results"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.get("id").and_then(|s| s.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        if q.category == "workspace_boundary" {
            ws_boundary_n += 1;
            if q.forbidden_or_trap_doc_ids
                .iter()
                .any(|f| hit_ids.iter().any(|h| h == f))
            {
                ws_boundary_leaks += 1;
            }
        }

        if !q.expect_abstain && !q.supporting_span_doc_ids.is_empty() {
            answerable_n += 1;
            r5_sum += recall_at_k(&hit_ids, &q.supporting_span_doc_ids, 5);
            r10_sum += recall_at_k(&hit_ids, &q.supporting_span_doc_ids, 10);
            ndcg_sum += ndcg_at_k(&hit_ids, &q.supporting_span_doc_ids, &[], 10);
            let rr = hit_ids
                .iter()
                .position(|id| q.supporting_span_doc_ids.iter().any(|e| e == id))
                .map(|p| 1.0 / (p as f64 + 1.0))
                .unwrap_or(0.0);
            mrr_sum += rr;

            let top5: Vec<&String> = hit_ids.iter().take(5).collect();
            let uniq: HashSet<&String> = top5.iter().copied().collect();
            if !top5.is_empty() {
                dup_sum += (top5.len() - uniq.len()) as f64 / top5.len() as f64;
            }
            for trap in &q.forbidden_or_trap_doc_ids {
                trap_total += 1;
                if !hit_ids.iter().any(|h| h == trap) {
                    trap_excluded += 1;
                }
            }
        }
    }

    let (live_status, live_note, exec_mode, exec_loc) = match live_target {
        None => (
            EvalModelStatus::Skipped,
            "Real-model generation skipped in fast retrieval-only CI run (explicitly marked skipped, never mislabeled as live LLM).".to_string(),
            EvalExecutionMode::RetrievalOnly,
            "local_retrieval_only".to_string(),
        ),
        Some(target) if target.endpoint_url.as_deref().unwrap_or("").trim().is_empty() => (
            EvalModelStatus::Unavailable,
            format!(
                "Real model '{}' ({}) unavailable: endpoint_url not configured.",
                target.model_id, target.provider
            ),
            EvalExecutionMode::RetrievalOnly,
            target.execution_location.clone(),
        ),
        Some(target) => (
            EvalModelStatus::Skipped,
            format!(
                "Live model '{}' configured at {} — execute via scheduled/manual real-model runner.",
                target.model_id,
                target.endpoint_url.as_deref().unwrap_or("")
            ),
            if target.execution_location == "cloud" {
                EvalExecutionMode::RealModelCloud
            } else {
                EvalExecutionMode::RealModelLocal
            },
            target.execution_location.clone(),
        ),
    };

    let denom = answerable_n.max(1) as f64;
    Ok(VersionedDatasetEvalReport {
        metadata: EvalRunMetadata {
            execution_mode: exec_mode,
            execution_location: exec_loc,
            dataset_version: dataset.dataset_version.clone(),
            prompt_version: "retrieval-only-v1".to_string(),
            embedding_model: model_name,
            embedding_version,
            is_hash_embedding: is_hash,
            config_params: serde_json::json!({
                "limit": 10,
                "dataset_schema": dataset.schema_version,
            }),
        },
        total_queries: dataset.queries.len(),
        answerable_queries: answerable_n,
        workspace_boundary_queries: ws_boundary_n,
        workspace_boundary_leaks: ws_boundary_leaks,
        workspace_boundary_compliance: if ws_boundary_n == 0 {
            1.0
        } else {
            (ws_boundary_n - ws_boundary_leaks) as f64 / ws_boundary_n as f64
        },
        recall_at_5: r5_sum / denom,
        recall_at_10: r10_sum / denom,
        mrr: mrr_sum / denom,
        ndcg_at_10: ndcg_sum / denom,
        superseded_exclusion_rate: if trap_total == 0 {
            1.0
        } else {
            trap_excluded as f64 / trap_total as f64
        },
        duplication_rate: dup_sum / denom,
        category_counts: cat_counts,
        live_model_status: live_status,
        live_model_note: live_note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn evaluates_versioned_320_query_dataset_with_zero_workspace_leaks_and_honest_mode_labels() {
        let dataset_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../datasets/rag_eval_v1.json");
        let ds = load_versioned_dataset(&dataset_path).expect("load rag_eval_v1.json");
        assert!(ds.total_queries >= 300, "got {}", ds.total_queries);
        assert_eq!(ds.categories.len(), 9);

        let report = evaluate_versioned_dataset_retrieval(&ds, None).expect("eval");
        assert_eq!(report.metadata.dataset_version, "rag-eval-v1.0.0");
        assert_eq!(
            report.metadata.execution_mode,
            EvalExecutionMode::RetrievalOnly
        );
        assert_eq!(report.live_model_status, EvalModelStatus::Skipped);
        assert_eq!(report.workspace_boundary_queries, 32);
        assert_eq!(report.workspace_boundary_leaks, 0);
        assert_eq!(report.workspace_boundary_compliance, 1.0);
        assert_eq!(report.superseded_exclusion_rate, 1.0);
        assert_eq!(report.duplication_rate, 0.0);
        assert!(
            report.recall_at_5 >= 0.97,
            "recall@5={}",
            report.recall_at_5
        );
        assert!(
            report.recall_at_10 >= 0.98,
            "recall@10={}",
            report.recall_at_10
        );
        assert!(report.mrr >= 0.86, "mrr={}", report.mrr);
        assert!(report.ndcg_at_10 >= 0.87, "ndcg@10={}", report.ndcg_at_10);
    }

    #[test]
    fn evaluates_precomputed_neural_embeddings_with_honest_non_hash_metadata() {
        let dataset = VersionedRagDataset {
            dataset_version: "neural-smoke-v1".into(),
            schema_version: "1.0".into(),
            total_documents: 2,
            total_queries: 1,
            categories: vec!["korean_long_doc".into()],
            documents: vec![
                RagEvalDatasetDocument {
                    doc_id: "doc-active".into(),
                    workspace_id: "personal".into(),
                    title: "2026 표준계약서 개정안".into(),
                    text: "본 계약의 단가는 1억 2천만 원이며 납품 기한은 2026-06-30이다.".into(),
                    valid_from: Some("2026-01-01T00:00:00".into()),
                    valid_to: None,
                    superseded_by: None,
                    source_uri: "file:///contracts/2026.hwpx".into(),
                },
                RagEvalDatasetDocument {
                    doc_id: "doc-old".into(),
                    workspace_id: "personal".into(),
                    title: "2024 구버전 계약서".into(),
                    text: "기존 단가는 8천만 원이었다.".into(),
                    valid_from: Some("2024-01-01T00:00:00".into()),
                    valid_to: Some("2025-12-31T23:59:59".into()),
                    superseded_by: Some("doc-active".into()),
                    source_uri: "file:///contracts/2024.hwpx".into(),
                },
            ],
            queries: vec![RagEvalDatasetQuery {
                id: "q1".into(),
                category: "korean_long_doc".into(),
                workspace_id: "personal".into(),
                as_of: None,
                query: "현재 계약 단가와 납품 기한은?".into(),
                expected_key_claims: vec!["1억 2천만 원".into()],
                supporting_span_doc_ids: vec!["doc-active".into()],
                acceptable_alternatives: Vec::new(),
                forbidden_or_trap_doc_ids: vec!["doc-old".into()],
                expect_abstain: false,
                abstention_condition: None,
            }],
        };
        let mut embeddings = EvalEmbeddings {
            model_id: "onnx:google/embeddinggemma-2".into(),
            documents: BTreeMap::new(),
            queries: BTreeMap::new(),
        };
        embeddings
            .documents
            .insert("doc-active".into(), vec![0.95, 0.31, 0.0, 0.0]);
        embeddings
            .documents
            .insert("doc-old".into(), vec![0.10, 0.99, 0.0, 0.0]);
        embeddings
            .queries
            .insert("q1".into(), vec![0.96, 0.28, 0.0, 0.0]);

        let report =
            evaluate_versioned_dataset_retrieval_with_embeddings(&dataset, None, Some(&embeddings))
                .expect("neural eval");
        assert!(!report.metadata.is_hash_embedding);
        assert_eq!(
            report.metadata.embedding_model,
            "onnx:google/embeddinggemma-2"
        );
        assert_eq!(report.metadata.embedding_version, "4d-neural-v1");
        assert_eq!(report.recall_at_5, 1.0);
        assert_eq!(report.superseded_exclusion_rate, 1.0);
    }

    #[test]
    fn the_seeded_vector_lane_answers_every_query() {
        use crate::vector_alignment::{
            vector_search_aligned, VectorQueryInput, VectorSearchOptions,
        };

        let dataset_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../datasets/rag_eval_v1.json");
        let ds = load_versioned_dataset(&dataset_path).expect("load rag_eval_v1.json");
        let embedder = LocalEmbeddingModel::new(384);
        let conn = seed_versioned_dataset(&ds, &embedder, UpdatedAtMode::Constant).expect("seed");
        let blob_bytes: i64 = conn
            .query_row(
                "SELECT MAX(length(embedding)) FROM vector_embeddings",
                [],
                |row| row.get(0),
            )
            .expect("blob size");
        assert_eq!(blob_bytes, 384 * 4);
        let mut silent = Vec::new();
        let mut total = 0usize;
        for query in &ds.queries {
            let scope = Scope::for_workspace(&query.workspace_id);
            let vector = embedder.embed(&query.query);
            let payload = vector_search_aligned(
                &conn,
                VectorQueryInput::Precomputed {
                    model_id: embedder.model_id(),
                    vector: &vector,
                    is_hash_fallback: true,
                    fresh: &[],
                },
                &query.query,
                &VectorSearchOptions {
                    limit: 20,
                    min_score: 0.05,
                    scope: Some(&scope),
                    include_historical: true,
                },
            )
            .expect("vector search");
            let found = payload["matches"].as_array().map_or(0, Vec::len);
            total += found;
            if found == 0 {
                silent.push(query.id.clone());
            }
        }
        assert!(total >= 6_000, "vector lane returned {total} matches");
        assert!(silent.len() <= 5, "silent vector queries: {silent:?}");
    }

    #[test]
    fn precomputed_vectors_seed_their_own_dimension_and_model() {
        let dataset_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../datasets/rag_eval_v1.json");
        let mut ds = load_versioned_dataset(&dataset_path).expect("load rag_eval_v1.json");
        ds.documents.truncate(1);
        let doc_id = ds.documents[0].doc_id.clone();
        let vectors = EvalEmbeddings {
            model_id: "huggingface:test:3".into(),
            documents: BTreeMap::from([(doc_id.clone(), vec![0.5, 0.25, 0.125])]),
            queries: BTreeMap::new(),
        };
        let embedder = LocalEmbeddingModel::new(384);
        let conn =
            seed_versioned_dataset_with(&ds, &embedder, UpdatedAtMode::ValidFrom, Some(&vectors))
                .expect("seed");
        let (dim, model, bytes): (i64, String, i64) = conn
            .query_row(
                "SELECT embedding_dim, embedding_model, length(embedding) FROM vector_embeddings",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("row");
        assert_eq!((dim, model.as_str(), bytes), (3, "huggingface:test:3", 12));
        assert!(vectors.query("missing").is_err());
        let empty = EvalEmbeddings::default();
        assert!(
            seed_versioned_dataset_with(&ds, &embedder, UpdatedAtMode::Constant, Some(&empty))
                .is_err()
        );
        assert_eq!(
            eval_passage_text(&ds.documents[0]),
            lattice_base::pytext::clean_text(&format!(
                "{}\n{}\n",
                ds.documents[0].title, ds.documents[0].text
            ))
        );
    }
}
