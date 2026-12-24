use std::path::Path;
use std::sync::Arc;

use lattice_harness_api::retrieval::EmbedKind;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use ort::session::Session;
use tokenizers::{EncodeInput, Tokenizer};

use super::embedder::{normalize, pool};
use super::image::preprocess;
use super::manifest::{
    load_verified, onnx_error, ImagePreprocess, ModelKind, ModelManifest, MODEL_FILE,
    TEXT_MODEL_FILE,
};
use super::resilient::{GraphSource, OnnxSession};
use super::session::{
    encode, open_graph, pick_output, prepare_tokenizer, run, run_pixels, OutputTensor,
    ProviderPreference, SessionReport,
};

pub const VISION_BATCH: usize = 8;
pub const TEXT_BATCH: usize = 32;
pub const IMAGE_INPUTS: [&str; 3] = ["pixel_values", "image", "input"];
pub const IMAGE_OUTPUTS: [&str; 4] = [
    "image_embeds",
    "image_embeddings",
    "pooler_output",
    "embeddings",
];
pub const TEXT_OUTPUTS: [&str; 5] = [
    "text_embeds",
    "text_embeddings",
    "pooler_output",
    "sentence_embedding",
    "last_hidden_state",
];

pub trait VisionEncoder: Send + Sync {
    fn model_id(&self) -> String;
    fn dimensions(&self) -> usize;
    fn embed_images(&self, images: Vec<Vec<u8>>) -> BoxFuture<'_, HarnessResult<Vec<Vec<f32>>>>;
    fn embed_texts(&self, texts: Vec<String>) -> BoxFuture<'_, HarnessResult<Vec<Vec<f32>>>>;
}

pub fn vision_model_id(manifest: &ModelManifest) -> String {
    format!("onnx-vision:{}:{}", manifest.name, manifest.dimensions)
}

struct VisionInner {
    image_session: OnnxSession,
    text_session: OnnxSession,
    tokenizer: Tokenizer,
    manifest: ModelManifest,
    preprocess: ImagePreprocess,
    image_input: String,
    image_output: String,
    text_output: String,
}

#[derive(Clone)]
pub struct OrtVisionEncoder {
    inner: Arc<VisionInner>,
}

impl std::fmt::Debug for OrtVisionEncoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrtVisionEncoder")
            .field("name", &self.inner.manifest.name)
            .field("dimensions", &self.inner.manifest.dimensions)
            .field("provider", &self.inner.image_session.report().provider)
            .finish()
    }
}

fn pick_input(session: &Session, declared: Option<&str>) -> HarnessResult<String> {
    let names: Vec<&str> = session
        .inputs()
        .iter()
        .map(|outlet| outlet.name())
        .collect();
    if let Some(declared) = declared {
        return names
            .iter()
            .find(|name| **name == declared)
            .map(|name| name.to_string())
            .ok_or_else(|| {
                onnx_error(format!("vision model has no input named {declared}"), false)
            });
    }
    if names.len() != 1 {
        if let Some(found) = IMAGE_INPUTS.iter().find(|name| names.contains(name)) {
            return Ok(found.to_string());
        }
        return Err(onnx_error(
            format!("vision model must take one pixel input; found {names:?}"),
            false,
        ));
    }
    names
        .first()
        .map(|name| name.to_string())
        .ok_or_else(|| onnx_error("vision model declares no inputs", false))
}

impl OrtVisionEncoder {
    pub fn open(dir: &Path, preference: ProviderPreference) -> HarnessResult<Self> {
        let verified = load_verified(dir, ModelKind::Vision)?;
        let preprocess =
            verified.manifest.image.clone().ok_or_else(|| {
                HarnessError::invalid("vision manifest has no image preprocessing")
            })?;
        let tokenizer = prepare_tokenizer(&verified.tokenizer, verified.manifest.max_length)?;
        let (image_session, report) = open_graph(&verified.graph(), preference)?;
        let (text_session, text_report) = open_graph(&verified.text_graph(), preference)?;
        let image_input = pick_input(&image_session, preprocess.input.as_deref())?;
        let image_output = pick_output(
            &image_session,
            verified.manifest.output.as_deref(),
            &IMAGE_OUTPUTS,
        )?;
        let text_output = pick_output(
            &text_session,
            verified.manifest.text_output.as_deref(),
            &TEXT_OUTPUTS,
        )?;
        let image_session = OnnxSession::new(
            image_session,
            report,
            GraphSource::of(&verified, MODEL_FILE),
        );
        let text_session = OnnxSession::new(
            text_session,
            text_report,
            GraphSource::of(&verified, TEXT_MODEL_FILE),
        );
        Ok(Self {
            inner: Arc::new(VisionInner {
                image_session,
                text_session,
                tokenizer,
                manifest: verified.manifest,
                preprocess,
                image_input,
                image_output,
                text_output,
            }),
        })
    }

    pub fn manifest(&self) -> &ModelManifest {
        &self.inner.manifest
    }

    pub fn report(&self) -> SessionReport {
        let image = self.inner.image_session.report();
        let text = self.inner.text_session.report();
        SessionReport {
            provider: if image.provider == text.provider {
                image.provider
            } else {
                format!("{}+{}", image.provider, text.provider)
            },
            fallback: image.fallback.or(text.fallback),
        }
    }

    pub fn embed_images_blocking(&self, images: &[Vec<u8>]) -> HarnessResult<Vec<Vec<f32>>> {
        self.inner.embed_images(images)
    }

    pub fn embed_texts_blocking(&self, texts: &[String]) -> HarnessResult<Vec<Vec<f32>>> {
        self.inner.embed_texts(texts)
    }
}

pub fn rows(
    tensor: &OutputTensor,
    batch: usize,
    dimensions: usize,
) -> HarnessResult<Vec<Vec<f32>>> {
    let shape: Vec<usize> = tensor
        .shape
        .iter()
        .map(|value| usize::try_from(*value).unwrap_or(0))
        .collect();
    let fits = match shape.as_slice() {
        [rows, hidden] => *rows == batch && *hidden == dimensions,
        [rows, 1, hidden] => *rows == batch && *hidden == dimensions,
        _ => false,
    };
    if !fits || tensor.data.len() != batch * dimensions {
        return Err(onnx_error(
            format!(
                "vision output shape {:?} does not match batch {batch} and dimensions {dimensions}",
                tensor.shape
            ),
            false,
        ));
    }
    Ok(tensor
        .data
        .chunks(dimensions)
        .map(|row| normalize(row.to_vec()))
        .collect())
}

impl VisionInner {
    fn embed_images(&self, images: &[Vec<u8>]) -> HarnessResult<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(images.len());
        for chunk in images.chunks(VISION_BATCH) {
            let pixels = preprocess(chunk, &self.preprocess)?;
            let shape = pixels.shape();
            let tensor = run_pixels(
                &self.image_session,
                &self.image_input,
                shape,
                pixels.data,
                &self.image_output,
            )?;
            out.extend(rows(&tensor, chunk.len(), self.manifest.dimensions)?);
        }
        Ok(out)
    }

    fn embed_texts(&self, texts: &[String]) -> HarnessResult<Vec<Vec<f32>>> {
        let prefix = self.manifest.prefix(EmbedKind::Query);
        let mut out = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(TEXT_BATCH) {
            let inputs: Vec<EncodeInput<'_>> = chunk
                .iter()
                .map(|text| EncodeInput::from(format!("{prefix}{text}")))
                .collect();
            let encoded = encode(&self.tokenizer, inputs)?;
            if encoded.seq == 0 {
                out.extend(std::iter::repeat_n(
                    vec![0.0; self.manifest.dimensions],
                    chunk.len(),
                ));
                continue;
            }
            let tensor = run(&self.text_session, &encoded, &self.text_output)?;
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

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> HarnessResult<T> + Send + 'static,
) -> HarnessResult<T> {
    lattice_base::resource::tasks::spawn_cpu(
        "onnx.vision",
        lattice_base::resource::WorkClass::current_or(
            lattice_base::resource::WorkClass::Foreground,
        ),
        work,
    )
    .await
    .map_err(|error| HarnessError::internal(format!("onnx vision task: {error}")))?
}

impl VisionEncoder for OrtVisionEncoder {
    fn model_id(&self) -> String {
        vision_model_id(&self.inner.manifest)
    }

    fn dimensions(&self) -> usize {
        self.inner.manifest.dimensions
    }

    fn embed_images(&self, images: Vec<Vec<u8>>) -> BoxFuture<'_, HarnessResult<Vec<Vec<f32>>>> {
        Box::pin(async move {
            if images.is_empty() {
                return Ok(Vec::new());
            }
            let inner = Arc::clone(&self.inner);
            blocking(move || inner.embed_images(&images)).await
        })
    }

    fn embed_texts(&self, texts: Vec<String>) -> BoxFuture<'_, HarnessResult<Vec<Vec<f32>>>> {
        Box::pin(async move {
            if texts.is_empty() {
                return Ok(Vec::new());
            }
            let inner = Arc::clone(&self.inner);
            blocking(move || inner.embed_texts(&texts)).await
        })
    }
}
