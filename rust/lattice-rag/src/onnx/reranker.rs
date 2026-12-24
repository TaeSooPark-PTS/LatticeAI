use std::path::Path;
use std::sync::Arc;

use lattice_harness_api::retrieval::{ChannelScore, Reranker, RetrievalChannel, RetrievedChunk};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use tokenizers::{EncodeInput, Tokenizer};

use super::manifest::{load_verified, onnx_error, ModelKind, ModelManifest, MODEL_FILE};
use super::resilient::{GraphSource, OnnxSession};
use super::session::{
    encode, open_session, pick_output, prepare_tokenizer, run, OutputTensor, ProviderPreference,
    SessionReport,
};

pub const RERANK_BATCH: usize = 16;
pub const RERANK_OUTPUTS: [&str; 2] = ["logits", "scores"];

struct RerankInner {
    session: OnnxSession,
    tokenizer: Tokenizer,
    manifest: ModelManifest,
    output: String,
}

#[derive(Clone)]
pub struct OrtReranker {
    inner: Arc<RerankInner>,
}

impl std::fmt::Debug for OrtReranker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrtReranker")
            .field("name", &self.inner.manifest.name)
            .field("provider", &self.inner.session.report().provider)
            .finish()
    }
}

impl OrtReranker {
    pub fn open(dir: &Path, preference: ProviderPreference) -> HarnessResult<Self> {
        let verified = load_verified(dir, ModelKind::Reranker)?;
        let tokenizer = prepare_tokenizer(&verified.tokenizer, verified.manifest.max_length)?;
        let (session, report) = open_session(&verified, preference)?;
        let output = pick_output(
            &session,
            verified.manifest.output.as_deref(),
            &RERANK_OUTPUTS,
        )?;
        let session = OnnxSession::new(session, report, GraphSource::of(&verified, MODEL_FILE));
        Ok(Self {
            inner: Arc::new(RerankInner {
                session,
                tokenizer,
                manifest: verified.manifest,
                output,
            }),
        })
    }

    pub fn manifest(&self) -> &ModelManifest {
        &self.inner.manifest
    }

    pub fn report(&self) -> SessionReport {
        self.inner.session.report()
    }

    pub fn score_blocking(&self, query: &str, documents: &[String]) -> HarnessResult<Vec<f32>> {
        self.inner.score(query, documents)
    }
}

impl RerankInner {
    fn score(&self, query: &str, documents: &[String]) -> HarnessResult<Vec<f32>> {
        let query = format!("{}{query}", self.manifest.query_prefix);
        let mut scores = Vec::with_capacity(documents.len());
        for batch in documents.chunks(RERANK_BATCH) {
            let inputs: Vec<EncodeInput<'_>> = batch
                .iter()
                .map(|document| {
                    EncodeInput::from((
                        query.clone(),
                        format!("{}{document}", self.manifest.document_prefix),
                    ))
                })
                .collect();
            let encoded = encode(&self.tokenizer, inputs)?;
            if encoded.seq == 0 {
                scores.extend(std::iter::repeat_n(0.5, batch.len()));
                continue;
            }
            let tensor = run(&self.session, &encoded, &self.output)?;
            scores.extend(logits(&tensor, encoded.batch)?.into_iter().map(sigmoid));
        }
        Ok(scores)
    }
}

pub fn logits(tensor: &OutputTensor, batch: usize) -> HarnessResult<Vec<f32>> {
    let shape: Vec<usize> = tensor
        .shape
        .iter()
        .map(|value| usize::try_from(*value).unwrap_or(0))
        .collect();
    let width = match shape.as_slice() {
        [rows] if *rows == batch => 1,
        [rows, width] if *rows == batch && (*width == 1 || *width == 2) => *width,
        _ => {
            return Err(onnx_error(
                format!(
                    "reranker output shape {:?} is not [batch, 1|2]",
                    tensor.shape
                ),
                false,
            ))
        }
    };
    if tensor.data.len() < batch * width {
        return Err(onnx_error(
            "reranker output is shorter than its shape",
            false,
        ));
    }
    Ok(tensor
        .data
        .chunks(width)
        .take(batch)
        .map(|row| row[width - 1])
        .collect())
}

pub fn sigmoid(logit: f32) -> f32 {
    1.0 / (1.0 + (-logit).exp())
}

pub fn document_text(chunk: &RetrievedChunk) -> String {
    if chunk.context_header.trim().is_empty() {
        chunk.text.clone()
    } else {
        format!("{}\n{}", chunk.context_header, chunk.text)
    }
}

pub fn order(chunks: Vec<RetrievedChunk>, scores: &[f32], top_k: usize) -> Vec<RetrievedChunk> {
    let mut ranked: Vec<(usize, f32, RetrievedChunk)> = chunks
        .into_iter()
        .enumerate()
        .map(|(position, chunk)| {
            let score = scores
                .get(position)
                .copied()
                .filter(|s| s.is_finite())
                .unwrap_or(f32::MIN);
            (position, score, chunk)
        })
        .collect();
    ranked.sort_by(|left, right| right.1.total_cmp(&left.1).then(left.0.cmp(&right.0)));
    ranked.truncate(top_k.max(1));
    ranked
        .into_iter()
        .enumerate()
        .map(|(rank, (_, score, mut chunk))| {
            chunk.channel_scores.push(ChannelScore {
                channel: RetrievalChannel::Rerank,
                rank: u32::try_from(rank + 1).unwrap_or(u32::MAX),
                score,
            });
            chunk
        })
        .collect()
}

impl Reranker for OrtReranker {
    fn rerank<'a>(
        &'a self,
        query: &'a str,
        chunks: Vec<RetrievedChunk>,
        top_k: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            if chunks.is_empty() {
                return Ok(chunks);
            }
            let inner = Arc::clone(&self.inner);
            let query = query.to_string();
            let documents: Vec<String> = chunks.iter().map(document_text).collect();
            let scores = lattice_base::resource::tasks::spawn_cpu(
                "onnx.rerank",
                lattice_base::resource::WorkClass::current_or(
                    lattice_base::resource::WorkClass::Interactive,
                ),
                move || inner.score(&query, &documents),
            )
            .await
            .map_err(|error| HarnessError::internal(format!("onnx rerank task: {error}")))??;
            Ok(order(chunks, &scores, top_k))
        })
    }
}
