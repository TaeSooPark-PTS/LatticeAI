use std::path::Path;

use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_egress::text_models::TextModels;
use lattice_egress::worker::WorkerSeamClient;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_ingest_pipeline::parts::DocumentParts;
use lattice_store_api::graph::IngestStatus;
use lattice_store_api::graph::{ChunkPiece, IngestContentRequest, IngestionRecord, SuppliedVector};
use lattice_store_api::mutation::{GraphWritePort, MutationBatch};
use serde_json::{json, Map, Value};

use crate::local_files_api::enrich::{self, SeamEmbedBatch, SeamEmbedOutcome};

use lattice_ingest_pipeline::incremental_sync::{NOTE_SOURCE_TYPE, PIPELINE_NAME};
pub const INGEST_INFLIGHT: usize = 4;

#[derive(Debug)]
pub enum NoteIngestError {
    Empty,
    Write(String),
    Task(String),
    Client(String),
}

impl std::fmt::Display for NoteIngestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoteIngestError::Empty => write!(
                formatter,
                "empty content: note ingestion requires non-empty text"
            ),
            NoteIngestError::Write(detail) => {
                write!(formatter, "the Brain refused the note: {detail}")
            }
            NoteIngestError::Task(detail) => {
                write!(formatter, "the note write did not finish: {detail}")
            }
            NoteIngestError::Client(detail) => {
                write!(formatter, "enrichment client: {detail}")
            }
        }
    }
}

impl std::error::Error for NoteIngestError {}

#[derive(Debug, Clone)]
pub struct NoteSubmission {
    pub title: String,
    pub content: String,
    pub source: Option<String>,
    pub metadata: Map<String, Value>,
    /// Chunks of the tables parsed from the file, next to those cut from its text.
    pub table_chunks: Vec<ChunkPiece>,
    pub parts: DocumentParts,
}

impl NoteSubmission {
    pub fn from_watched_file(
        root: &Path,
        relative_path: &str,
        content: &str,
        watch_id: Option<&str>,
    ) -> Self {
        let path = root.join(relative_path);
        let title = Path::new(relative_path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| relative_path.to_string());
        let mut metadata = Map::new();
        metadata.insert("relative_path".into(), Value::from(relative_path));
        metadata.insert("path".into(), Value::from(path.display().to_string()));
        metadata.insert("folder_watch".into(), Value::Bool(true));
        metadata.insert("detected_by".into(), Value::from("lattice-ingest"));
        if let Some(watch_id) = watch_id {
            metadata.insert("watch_id".into(), Value::from(watch_id));
        }
        Self {
            title,
            content: content.to_string(),
            source: Some(path.display().to_string()),
            metadata,
            table_chunks: Vec::new(),
            parts: DocumentParts::default(),
        }
    }

    pub fn content_request(
        &self,
        owner: Option<&str>,
        workspace_id: Option<&str>,
    ) -> IngestContentRequest {
        IngestContentRequest {
            source_type: NOTE_SOURCE_TYPE.to_string(),
            title: self.title.clone(),
            text: self.content.clone(),
            source_uri: self.source.clone(),
            owner: owner.filter(|value| !value.is_empty()).map(str::to_string),
            workspace_id: workspace_id
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            metadata: self.metadata.clone(),
            node_type: Some("Document".to_string()),
            ..Default::default()
        }
    }

    pub fn enrichment_text(&self) -> String {
        if self.title.is_empty() {
            self.content.clone()
        } else {
            format!("{}\n{}", self.title, self.content)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteReceipt {
    pub node_id: String,
    pub chunk_count: usize,
    pub duplicate: bool,
    pub provenance_id: Option<String>,
    pub indexed: bool,
    pub sections: usize,
    pub ingest_status: IngestStatus,
    pub embedding_mode: String,
    pub semantic: bool,
    pub degraded_reasons: Vec<String>,
    pub contract: Option<EmbeddingIndexContract>,
}

impl NoteReceipt {
    pub fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("status".into(), json!("ok"));
        obj.insert("node_id".into(), json!(self.node_id));
        obj.insert("chunk_count".into(), json!(self.chunk_count));
        obj.insert("duplicate".into(), json!(self.duplicate));
        obj.insert("provenance_id".into(), json!(self.provenance_id));
        obj.insert("indexed".into(), json!(self.indexed));
        obj.insert("sections".into(), json!(self.sections));
        obj.insert("ingest_status".into(), json!(self.ingest_status.as_str()));
        obj.insert("embedding_mode".into(), json!(self.embedding_mode));
        obj.insert("semantic".into(), json!(self.semantic));
        obj.insert("degraded_reasons".into(), json!(self.degraded_reasons));
        if let Some(contract) = &self.contract {
            if let Ok(value) = serde_json::to_value(contract) {
                obj.insert("embedding_contract".into(), value);
            }
        }
        Value::Object(obj)
    }
}

fn shares_source_between_items(metadata: &Map<String, Value>) -> bool {
    metadata.get("format").and_then(Value::as_str) == Some("ics")
}

#[derive(Debug, Clone)]
pub struct NoteIngestor {
    graph: GraphWriter,
    seam: Option<WorkerSeamClient>,
    text_models: TextModels,
}

impl NoteIngestor {
    pub fn new(graph: GraphWriter) -> Self {
        Self {
            graph,
            seam: None,
            text_models: TextModels::none(),
        }
    }

    pub fn with_text_models(mut self, models: TextModels) -> Self {
        self.text_models = models;
        self
    }

    pub fn text_models(&self) -> &TextModels {
        &self.text_models
    }

    pub fn with_seam(mut self, seam: WorkerSeamClient) -> Self {
        self.seam = Some(seam);
        self
    }

    pub fn with_worker_origin(self, origin: impl AsRef<str>) -> Result<Self, NoteIngestError> {
        let seam = WorkerSeamClient::new(origin)
            .map_err(|error| NoteIngestError::Client(error.to_string()))?;
        Ok(self.with_seam(seam))
    }

    pub fn graph(&self) -> &GraphWriter {
        &self.graph
    }

    pub fn seam(&self) -> Option<&WorkerSeamClient> {
        self.seam.as_ref()
    }

    async fn embed(&self, texts: &[String]) -> SeamEmbedOutcome {
        enrich::embed_texts_with_contract(&self.text_models, texts).await
    }

    pub async fn ingest_note(
        &self,
        note: &NoteSubmission,
        owner: Option<&str>,
        workspace_id: Option<&str>,
    ) -> Result<NoteReceipt, NoteIngestError> {
        if note.content.trim().is_empty() {
            return Err(NoteIngestError::Empty);
        }
        let enrichment = note.enrichment_text();
        let mime = enrich::mime_hint(&note.title).unwrap_or_default();
        let mut chunk_set = lattice_ingest_pipeline::chunk_pieces::chunk_set_for(
            &note.content,
            &note.title,
            &mime,
            &note.title,
        );
        chunk_set.children.extend(note.table_chunks.iter().cloned());
        let parents = chunk_set.parents.clone();
        let mut embed_texts = Vec::with_capacity(chunk_set.children.len() + 1);
        embed_texts.push(enrichment.clone());
        embed_texts.extend(chunk_set.embedding_inputs());
        let chunks = chunk_set.children;
        let extractor = enrich::Extractor::new(self.seam.as_ref());
        let (extracted, embed_outcome) = tokio::join!(
            extractor.extract(&enrichment, enrich::ExtractKind::Document),
            self.embed(&embed_texts),
        );
        let (embedding, chunk_batch) = split_note_embed(&embed_outcome, chunks.len());
        let chunks = enrich::attach_chunk_embeddings_from_batch(chunks, chunk_batch.as_ref(), true);

        let mut request = note.content_request(owner, workspace_id);
        extracted.record(&mut request.metadata);
        request.concepts = extracted.reply.concepts;
        request.triples = extracted.reply.triples;
        request.semantic = extracted.reply.semantic;
        request.embedding = embedding;
        request.chunks = chunks;
        request.parents = parents;

        let graph = self.graph.clone();
        let title = note.title.clone();
        let parts = note.parts.clone();
        let source_uri = note.source.clone();
        let mut metadata = request.metadata.clone();
        let owner = request.owner.clone();
        let workspace_id = request.workspace_id.clone();
        let outline_chunks = request.chunks.clone();
        let written = tokio::task::spawn_blocking(move || {
            let prior_contract = graph.current_index_contract().ok().flatten();
            let outcome = if shares_source_between_items(&request.metadata) {
                graph.ingest_content(&request)?
            } else {
                graph.ingest_content_superseding(&request)?
            };
            let overlay = lattice_ingest_pipeline::sections::build_overlay(
                &outline_chunks,
                &outcome.chunk_ids,
                &outcome.node_id,
                lattice_ingest_pipeline::sections::OverlayScope::new(
                    request.owner.as_deref(),
                    request.workspace_id.as_deref(),
                )
                .with_visibility(request.visibility.as_deref()),
            );
            let sections = if overlay.is_empty() {
                0
            } else {
                let sections = overlay.nodes.len();
                graph
                    .commit(&MutationBatch::overlay(overlay.nodes, overlay.edges))
                    .map_or(0, |_| sections)
            };
            if let Err(error) = lattice_ingest_pipeline::parts::store(
                &graph,
                &outcome.node_id,
                &title,
                &request.text,
                &parts,
                lattice_ingest_pipeline::sections::OverlayScope::new(
                    request.owner.as_deref(),
                    request.workspace_id.as_deref(),
                )
                .with_visibility(request.visibility.as_deref()),
            ) {
                tracing::warn!(
                    "document parts were not stored for {}: {error}",
                    outcome.node_id
                );
            }
            let supplied = supplied_for_note(
                &outcome.node_id,
                request.embedding.as_ref(),
                &outcome.chunk_ids,
                &request.chunks,
            );
            let vec_outcome = if !outcome.node_id.is_empty() {
                Some(graph.write_vectors_with(&outcome.node_id, &supplied))
            } else {
                None
            };
            let indexed = vec_outcome
                .as_ref()
                .is_some_and(|res| res.status != "failed");
            let incoming_contract = embed_outcome.contract().cloned();
            let prior_mismatch = prior_contract
                .as_ref()
                .zip(incoming_contract.as_ref())
                .is_some_and(|(prev, next)| !prev.is_compatible_with(next));
            let vec_reindex = vec_outcome.as_ref().is_some_and(|res| res.reindex_required);
            let active_contract = graph
                .current_index_contract()
                .ok()
                .flatten()
                .or(incoming_contract);
            let telemetry = enrich::build_enrichment_telemetry(
                false,
                Some(&embed_outcome),
                None,
                prior_mismatch || vec_reindex,
                indexed || !supplied.is_empty(),
                active_contract,
            );
            telemetry.apply_to_metadata(&mut metadata);
            let provenance = graph
                .record_ingestion(&IngestionRecord {
                    node_id: outcome.node_id.clone(),
                    source_type: NOTE_SOURCE_TYPE.to_string(),
                    pipeline: PIPELINE_NAME.to_string(),
                    source_uri,
                    content_hash: outcome.content_hash.clone(),
                    title: Some(title),
                    owner,
                    workspace_id,
                    captured_at: outcome.captured_at.clone(),
                    embedded: indexed,
                    duplicate: outcome.duplicate,
                    chunk_count: outcome.chunk_count as i64,
                    metadata,
                    ..Default::default()
                })
                .ok()
                .map(|row| row.id);
            Ok::<_, lattice_base::store::CoreError>(NoteReceipt {
                node_id: outcome.node_id,
                chunk_count: outcome.chunk_count,
                duplicate: outcome.duplicate,
                provenance_id: provenance,
                indexed,
                sections,
                ingest_status: telemetry.ingest_status,
                embedding_mode: telemetry.embedding_mode,
                semantic: telemetry.semantic,
                degraded_reasons: telemetry.degraded_reasons,
                contract: telemetry.contract,
            })
        })
        .await;
        match written {
            Ok(Ok(receipt)) => Ok(receipt),
            Ok(Err(error)) => Err(NoteIngestError::Write(error.to_string())),
            Err(error) => Err(NoteIngestError::Task(error.to_string())),
        }
    }
}

fn split_note_embed(
    outcome: &SeamEmbedOutcome,
    chunk_count: usize,
) -> (Option<SuppliedVector>, Option<SeamEmbedBatch>) {
    let SeamEmbedOutcome::Ready(batch) = outcome else {
        return (None, None);
    };
    let mut rows = batch.rows.clone();
    let document = if rows.is_empty() {
        None
    } else {
        let values = rows.remove(0);
        if values.is_empty() || batch.contract.validate_vector(&values).is_err() {
            None
        } else {
            Some(SuppliedVector {
                model_id: batch.contract.model_id.clone(),
                dim: batch.contract.dimension,
                values,
            })
        }
    };
    rows.truncate(chunk_count);
    let chunk_batch = if rows.iter().all(|row| row.is_empty()) {
        None
    } else {
        Some(SeamEmbedBatch {
            contract: batch.contract.clone(),
            rows,
        })
    };
    (document, chunk_batch)
}

fn supplied_for_note(
    node_id: &str,
    embedding: Option<&SuppliedVector>,
    chunk_ids: &[String],
    chunks: &[ChunkPiece],
) -> Vec<(String, SuppliedVector)> {
    let mut supplied = Vec::new();
    if let Some(vector) = embedding {
        if !vector.values.is_empty() {
            supplied.push((node_id.to_string(), vector.clone()));
        }
    }
    for (chunk_id, piece) in chunk_ids.iter().zip(chunks) {
        if let Some(vector) = &piece.embedding {
            if !vector.values.is_empty() {
                supplied.push((chunk_id.clone(), vector.clone()));
            }
        }
    }
    supplied
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
