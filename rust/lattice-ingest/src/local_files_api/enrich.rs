use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_egress::text_models::{TextModels, TextPurpose};
use lattice_egress::worker::WorkerSeamClient;
use lattice_ingest_pipeline::doc_ir::{table_chunks, DocIR, Table};
use lattice_ingest_pipeline::parse::{self, ParseError, ParsedDocument};
use lattice_ingest_pipeline::parts::DocumentParts;
use lattice_store_api::graph::{ChunkPiece, SuppliedVector};
use serde_json::{json, Map, Value};

pub(crate) use lattice_knowledge::extract::{ExtractKind, Extractor};

pub(crate) use super::upload_parse::{
    encode_base64, mime_hint, needs_parse, unwrap_upload_with_visibility,
};

pub(crate) const PARSE_PATH: &str = "/worker/parse";

/// Parses an uploaded or watched document.
///
/// Table blocks come only from the native parser; a document that the worker had to read has none.
pub(crate) async fn parse_document(
    seam: Option<&WorkerSeamClient>,
    filename: &str,
    bytes: &[u8],
) -> Result<Option<ParsedDocument>, ParseError> {
    let native = parse::parse_document(filename, bytes).await?;
    if native.as_ref().is_some_and(|parsed| {
        parsed
            .fields
            .get("needs_ocr_fallback")
            .and_then(Value::as_bool)
            != Some(true)
    }) {
        return Ok(native);
    }
    let native = native.filter(|document| {
        let parsed = &document.fields;
        !parsed_text(parsed).trim().is_empty()
            || parsed
                .get("pages")
                .and_then(Value::as_array)
                .is_some_and(|pages| !pages.is_empty())
    });
    let Some(seam) = seam else {
        return Ok(native);
    };
    let payload = seam
        .post_idempotent_compute(
            PARSE_PATH,
            &json!({
                "filename": filename,
                "content_b64": encode_base64(bytes),
            }),
        )
        .await
        .ok();
    Ok(payload
        .and_then(|value| match value {
            Value::Object(object)
                if native.as_ref().is_none_or(|document| {
                    let parsed = &document.fields;
                    !parsed_text(&object).trim().is_empty()
                        || (!parsed.contains_key("pages") && parsed_text(parsed).trim().is_empty())
                }) =>
            {
                Some(ParsedDocument {
                    fields: object,
                    ..ParsedDocument::default()
                })
            }
            _ => None,
        })
        .or(native))
}

/// The readable parts of one file.
#[derive(Debug, Default)]
pub(crate) struct FileText {
    pub text: String,
    /// Counts that are kept with the document.
    pub fields: Map<String, Value>,
    pub table_chunks: Vec<ChunkPiece>,
    pub parts: DocumentParts,
}

/// Reads the parts of a document away from the request threads.
pub(crate) async fn document_parts(
    filename: &str,
    bytes: &[u8],
    text: &str,
    blocks: &[DocIR],
) -> DocumentParts {
    let (filename, bytes) = (filename.to_owned(), bytes.to_vec());
    let (text, blocks) = (text.to_owned(), blocks.to_vec());
    tokio::task::spawn_blocking(move || DocumentParts::read(&filename, &bytes, &text, &blocks))
        .await
        .unwrap_or_default()
}

pub(crate) async fn file_text(
    seam: Option<&WorkerSeamClient>,
    filename: &str,
    bytes: &[u8],
) -> Result<FileText, String> {
    if !needs_parse(filename, bytes) {
        let text = lattice_text::legacy::decode_text(bytes).text.into_owned();
        let parts = document_parts(filename, bytes, &text, &[]).await;
        return Ok(FileText {
            text,
            parts,
            ..FileText::default()
        });
    }
    let document = parse_document(seam, filename, bytes)
        .await
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let mut parsed = document.fields;
    let text = parsed_text(&parsed);
    if let Some(pages) = parsed.get("pages").and_then(Value::as_array) {
        parsed.insert("pages".into(), json!(pages.len()));
    }
    parsed.retain(|key, value| {
        matches!(
            key.as_str(),
            "chars" | "pages" | "paragraphs" | "sheets" | "slides" | "sections"
        ) && value.as_u64().is_some()
    });
    let tables: Vec<&Table> = document.blocks.iter().filter_map(DocIR::as_table).collect();
    if !tables.is_empty() {
        parsed.insert("table_count".into(), json!(tables.len()));
    }
    if !document.table_issues.is_empty() {
        parsed.insert("table_issues".into(), json!(document.table_issues));
    }
    let table_chunks = table_chunks(tables);
    let parts = document_parts(filename, bytes, &text, &document.blocks).await;
    if let Some(audit) = &parts.sheet_audit {
        parsed.insert("sheet_audit".into(), audit.clone());
    }
    Ok(FileText {
        text,
        fields: parsed,
        table_chunks,
        parts,
    })
}

pub(crate) fn parsed_text(parsed: &Map<String, Value>) -> String {
    parsed
        .get("content")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| {
            parsed
                .get("preview")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
        })
        .unwrap_or("")
        .to_string()
}

#[derive(Debug, Clone)]
pub(crate) struct SeamEmbedBatch {
    pub contract: EmbeddingIndexContract,
    pub rows: Vec<Vec<f64>>,
}

#[derive(Debug, Clone)]
pub(crate) enum SeamEmbedOutcome {
    Unavailable,
    Rejected {
        reason: String,
        contract: Option<EmbeddingIndexContract>,
    },
    Ready(SeamEmbedBatch),
}

impl SeamEmbedOutcome {
    pub fn contract(&self) -> Option<&EmbeddingIndexContract> {
        match self {
            Self::Ready(batch) => Some(&batch.contract),
            Self::Rejected { contract, .. } => contract.as_ref(),
            Self::Unavailable => None,
        }
    }

    pub fn batch(&self) -> Option<&SeamEmbedBatch> {
        match self {
            Self::Ready(batch) => Some(batch),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EnrichmentTelemetry {
    pub ingest_status: lattice_store_api::graph::IngestStatus,
    pub embedding_mode: String,
    pub semantic: bool,
    pub degraded_reasons: Vec<String>,
    pub contract: Option<EmbeddingIndexContract>,
}

impl EnrichmentTelemetry {
    pub fn apply_to_json(&self, object: &mut Map<String, Value>) {
        object.insert(
            "ingest_status".into(),
            Value::String(self.ingest_status.as_str().to_string()),
        );
        object.insert(
            "embedding_mode".into(),
            Value::String(self.embedding_mode.clone()),
        );
        object.insert("semantic".into(), Value::Bool(self.semantic));
        object.insert("degraded_reasons".into(), json!(self.degraded_reasons));
        if let Some(contract) = &self.contract {
            if let Ok(value) = serde_json::to_value(contract) {
                object.insert("embedding_contract".into(), value);
            }
        }
    }

    pub fn apply_to_metadata(&self, metadata: &mut Map<String, Value>) {
        self.apply_to_json(metadata);
    }
}

fn push_unique(reasons: &mut Vec<String>, reason: impl Into<String>) {
    let value = reason.into();
    if !reasons.contains(&value) {
        reasons.push(value);
    }
}

pub(crate) fn build_enrichment_telemetry(
    parse_failed: bool,
    doc_embed: Option<&SeamEmbedOutcome>,
    chunk_embed: Option<&SeamEmbedOutcome>,
    reindex_required: bool,
    written_vectors: bool,
    contract_override: Option<EmbeddingIndexContract>,
) -> EnrichmentTelemetry {
    let mut degraded_reasons = Vec::new();
    if parse_failed {
        push_unique(&mut degraded_reasons, "parse_seam_unavailable");
    }

    let mut semantic = false;
    let mut saw_hash_batch = false;
    let mut detected_contract = None;

    for outcome in [doc_embed, chunk_embed].into_iter().flatten() {
        if detected_contract.is_none() {
            detected_contract = outcome.contract().cloned();
        }
        match outcome {
            SeamEmbedOutcome::Unavailable => {
                push_unique(&mut degraded_reasons, "embed_seam_unavailable");
            }
            SeamEmbedOutcome::Rejected { reason, .. } => {
                push_unique(
                    &mut degraded_reasons,
                    format!("embed_contract_invalid:{reason}"),
                );
            }
            SeamEmbedOutcome::Ready(batch) => {
                detected_contract = Some(batch.contract.clone());
                if batch.contract.is_semantic() {
                    semantic = true;
                } else {
                    saw_hash_batch = true;
                    push_unique(&mut degraded_reasons, "hash_fallback_embedding");
                }
            }
        }
    }

    if reindex_required {
        push_unique(&mut degraded_reasons, "embedding_contract_reindex_required");
    }
    if !written_vectors && !parse_failed {
        push_unique(&mut degraded_reasons, "vectors_not_indexed");
    }

    let contract = contract_override.or(detected_contract);
    let embedding_mode = if semantic {
        "semantic"
    } else if written_vectors || saw_hash_batch {
        if !semantic && written_vectors {
            push_unique(&mut degraded_reasons, "hash_fallback_embedding");
        }
        "hash_fallback"
    } else {
        "none"
    }
    .to_string();

    let ingest_status = if reindex_required {
        lattice_store_api::graph::IngestStatus::ReindexRequired
    } else if !degraded_reasons.is_empty() || !written_vectors {
        lattice_store_api::graph::IngestStatus::Partial
    } else {
        lattice_store_api::graph::IngestStatus::Complete
    };

    EnrichmentTelemetry {
        ingest_status,
        embedding_mode,
        semantic,
        degraded_reasons,
        contract,
    }
}

pub(crate) async fn embed_texts_with_contract(
    models: &TextModels,
    texts: &[String],
) -> SeamEmbedOutcome {
    if texts.is_empty() {
        return SeamEmbedOutcome::Unavailable;
    }
    match models.embed(texts, TextPurpose::Passage).await {
        Ok(batch) if batch.vectors.iter().all(|row| row.is_empty()) => {
            SeamEmbedOutcome::Unavailable
        }
        Ok(batch) => SeamEmbedOutcome::Ready(SeamEmbedBatch {
            contract: batch.contract,
            rows: batch.vectors,
        }),
        Err(error) if error.is_unavailable() || error.is_transient() => {
            SeamEmbedOutcome::Unavailable
        }
        Err(error) => SeamEmbedOutcome::Rejected {
            reason: error.to_string(),
            contract: None,
        },
    }
}

pub(crate) fn attach_chunk_embeddings_from_batch(
    mut chunks: Vec<ChunkPiece>,
    batch: Option<&SeamEmbedBatch>,
    accept: bool,
) -> Vec<ChunkPiece> {
    if !accept {
        return chunks;
    }
    let Some(batch) = batch else {
        return chunks;
    };
    for (piece, values) in chunks.iter_mut().zip(&batch.rows) {
        if values.is_empty() || batch.contract.validate_vector(values).is_err() {
            continue;
        }
        piece.embedding = Some(SuppliedVector {
            model_id: batch.contract.model_id.clone(),
            dim: batch.contract.dimension,
            values: values.clone(),
        });
    }
    chunks
}

pub(crate) fn first_vector_from_batch(batch: Option<&SeamEmbedBatch>) -> Option<SuppliedVector> {
    let batch = batch?;
    let values = batch.rows.first()?.clone();
    if values.is_empty() || batch.contract.validate_vector(&values).is_err() {
        return None;
    }
    Some(SuppliedVector {
        model_id: batch.contract.model_id.clone(),
        dim: batch.contract.dimension,
        values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_pieces_carry_strategy_fields() {
        let pieces = lattice_ingest_pipeline::chunk_pieces::chunk_set_for(
            "hello world from lattice",
            "note.md",
            "text/markdown",
            "note.md",
        )
        .children;
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].fields["strategy"], json!("markdown"));
        assert!(pieces[0].embedding.is_none());
    }

    #[test]
    fn attach_accepts_semantic_provider_vectors_and_rejects_dim_mismatch() {
        let pieces = lattice_ingest_pipeline::chunk_pieces::chunk_set_for(
            "hello world from lattice",
            "note.txt",
            "",
            "note",
        )
        .children;
        let semantic_batch = SeamEmbedBatch {
            contract: EmbeddingIndexContract::from_semantic(
                "huggingface",
                "huggingface:google/embeddinggemma-2:768",
                4,
            ),
            rows: vec![vec![0.5, 0.5, 0.5, 0.5]],
        };
        let attached =
            attach_chunk_embeddings_from_batch(pieces.clone(), Some(&semantic_batch), true);
        let embedded = attached[0]
            .embedding
            .as_ref()
            .expect("semantic provider vector must not be dropped");
        assert_eq!(embedded.model_id, "huggingface:google/embeddinggemma-2:768");
        assert_eq!(embedded.dim, 4);

        let mismatched_batch = SeamEmbedBatch {
            contract: EmbeddingIndexContract::from_semantic(
                "openai",
                "openai:text-embedding-3-small",
                3,
            ),
            rows: vec![vec![1.0, 2.0]],
        };
        let skipped = attach_chunk_embeddings_from_batch(pieces, Some(&mismatched_batch), true);
        assert!(skipped[0].embedding.is_none());
    }
}
