use std::path::Path;
use std::sync::Arc;

use lattice_harness_api::retrieval::{EmbedKind, Embedder};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use tokenizers::{EncodeInput, Tokenizer};

use super::manifest::{load_verified, onnx_error, ModelKind, ModelManifest, Pooling, MODEL_FILE};
use super::resilient::{GraphSource, OnnxSession};
use super::session::{
    encode, open_session, pick_output, prepare_tokenizer, run, Encoded, OutputTensor,
    ProviderPreference, SessionReport,
};
use crate::embed::IndexedEmbedder;

pub const EMBED_BATCH: usize = 32;
pub const EMBED_OUTPUTS: [&str; 4] = [
    "sentence_embedding",
    "last_hidden_state",
    "embeddings",
    "pooler_output",
];

struct EmbedInner {
    session: OnnxSession,
    tokenizer: Tokenizer,
    manifest: ModelManifest,
    output: String,
}

#[derive(Clone)]
pub struct OrtEmbedder {
    inner: Arc<EmbedInner>,
}

impl std::fmt::Debug for OrtEmbedder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrtEmbedder")
            .field("name", &self.inner.manifest.name)
            .field("dimensions", &self.inner.manifest.dimensions)
            .field("provider", &self.inner.session.report().provider)
            .finish()
    }
}

impl OrtEmbedder {
    pub fn open(dir: &Path, preference: ProviderPreference) -> HarnessResult<Self> {
        let verified = load_verified(dir, ModelKind::Embedding)?;
        let tokenizer = prepare_tokenizer(&verified.tokenizer, verified.manifest.max_length)?;
        let (session, report) = open_session(&verified, preference)?;
        let output = pick_output(
            &session,
            verified.manifest.output.as_deref(),
            &EMBED_OUTPUTS,
        )?;
        let session = OnnxSession::new(session, report, GraphSource::of(&verified, MODEL_FILE));
        Ok(Self {
            inner: Arc::new(EmbedInner {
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

    pub fn embed_blocking(
        &self,
        texts: &[String],
        kind: EmbedKind,
    ) -> HarnessResult<Vec<Vec<f32>>> {
        self.inner.embed(texts, kind)
    }
}

impl EmbedInner {
    fn embed(&self, texts: &[String], kind: EmbedKind) -> HarnessResult<Vec<Vec<f32>>> {
        let prefix = self.manifest.prefix(kind);
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(EMBED_BATCH) {
            let inputs: Vec<EncodeInput<'_>> = batch
                .iter()
                .map(|text| EncodeInput::from(format!("{prefix}{text}")))
                .collect();
            let encoded = encode(&self.tokenizer, inputs)?;
            if encoded.seq == 0 {
                out.extend(std::iter::repeat_n(
                    vec![0.0; self.manifest.dimensions],
                    batch.len(),
                ));
                continue;
            }
            let tensor = run(&self.session, &encoded, &self.output)?;
            out.extend(pool(
                &tensor,
                &encoded,
                self.manifest.pooling,
                self.manifest.dimensions,
            )?);
        }
        Ok(out)
    }
}

fn dim(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

pub fn pool(
    tensor: &OutputTensor,
    encoded: &Encoded,
    pooling: Pooling,
    dimensions: usize,
) -> HarnessResult<Vec<Vec<f32>>> {
    let shape: Vec<usize> = tensor.shape.iter().copied().map(dim).collect();
    let rows = match shape.as_slice() {
        [batch, hidden] if *batch == encoded.batch && *hidden == dimensions => tensor
            .data
            .chunks(dimensions)
            .map(<[f32]>::to_vec)
            .collect::<Vec<_>>(),
        [batch, seq, hidden]
            if *batch == encoded.batch && *seq == encoded.seq && *hidden == dimensions =>
        {
            if pooling == Pooling::Pooled {
                return Err(onnx_error(
                    "manifest declares pooled output but the model returns token states",
                    false,
                ));
            }
            token_pool(&tensor.data, encoded, pooling, dimensions)
        }
        _ => {
            return Err(onnx_error(
                format!(
                    "model output shape {:?} does not match batch {} and dimensions {dimensions}",
                    tensor.shape, encoded.batch
                ),
                false,
            ))
        }
    };
    if rows.len() != encoded.batch || tensor.data.len() < encoded.batch * dimensions {
        return Err(onnx_error("model output is shorter than its shape", false));
    }
    Ok(rows.into_iter().map(normalize).collect())
}

fn token_pool(
    data: &[f32],
    encoded: &Encoded,
    pooling: Pooling,
    dimensions: usize,
) -> Vec<Vec<f32>> {
    let seq = encoded.seq;
    (0..encoded.batch)
        .map(|row| {
            let base = row * seq * dimensions;
            if pooling == Pooling::Cls {
                return data
                    .get(base..base + dimensions)
                    .map(<[f32]>::to_vec)
                    .unwrap_or_else(|| vec![0.0; dimensions]);
            }
            let mut sum = vec![0.0_f32; dimensions];
            let mut count = 0.0_f32;
            for position in 0..seq {
                if encoded.mask.get(row * seq + position).copied().unwrap_or(0) == 0 {
                    continue;
                }
                let start = base + position * dimensions;
                if let Some(token) = data.get(start..start + dimensions) {
                    for (total, value) in sum.iter_mut().zip(token) {
                        *total += value;
                    }
                    count += 1.0;
                }
            }
            if count > 0.0 {
                for total in &mut sum {
                    *total /= count;
                }
            }
            sum
        })
        .collect()
}

pub fn normalize(mut row: Vec<f32>) -> Vec<f32> {
    let norm = row.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > 0.0 && norm.is_finite() {
        for value in &mut row {
            *value /= norm;
        }
    }
    row
}

impl Embedder for OrtEmbedder {
    fn dimensions(&self) -> usize {
        self.inner.manifest.dimensions
    }

    fn embed<'a>(
        &'a self,
        texts: Vec<String>,
        kind: EmbedKind,
    ) -> BoxFuture<'a, HarnessResult<Vec<Vec<f32>>>> {
        Box::pin(async move {
            if texts.is_empty() {
                return Ok(Vec::new());
            }
            let inner = Arc::clone(&self.inner);
            lattice_base::resource::tasks::spawn_cpu(
                "onnx.embed",
                lattice_base::resource::WorkClass::current_or(
                    lattice_base::resource::WorkClass::Interactive,
                ),
                move || inner.embed(&texts, kind),
            )
            .await
            .map_err(|error| HarnessError::internal(format!("onnx embed task: {error}")))?
        })
    }
}

impl IndexedEmbedder for OrtEmbedder {
    fn index_model_id(&self) -> String {
        format!(
            "onnx:{}:{}",
            self.inner.manifest.name, self.inner.manifest.dimensions
        )
    }

    fn is_hash_fallback(&self) -> bool {
        false
    }
}
