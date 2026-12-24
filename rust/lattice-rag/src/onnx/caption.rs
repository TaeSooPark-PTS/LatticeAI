use std::path::Path;
use std::sync::Arc;

use lattice_harness_api::modality::{Caption, CaptionRequest, ImageCaptioner};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use ort::session::Session;
use ort::value::TensorElementType;
use tokenizers::Tokenizer;

use super::image::preprocess;
use super::manifest::{
    load_verified, onnx_error, Graph, ImagePreprocess, ModelKind, ModelManifest, DECODER_FILE,
    MODEL_FILE,
};
use super::media_config::CaptionConfig;
use super::resilient::{GraphSource, Inputs, OnnxSession};
use super::session::{
    float_input, input_names, input_type, integer_input, open_graph, pick_output, require_float,
    run_inputs, shape_usize, OutputTensor, ProviderPreference, SessionReport,
};
use super::vision::IMAGE_INPUTS;

pub const ENCODER_OUTPUTS: [&str; 2] = ["last_hidden_state", "encoder_hidden_states"];
pub const DECODER_OUTPUTS: [&str; 1] = ["logits"];
pub const HIDDEN_INPUT: &str = "encoder_hidden_states";
pub const HIDDEN_MASK_INPUT: &str = "encoder_attention_mask";
pub const IDS_INPUT: &str = "input_ids";

struct CaptionInner {
    encoder: OnnxSession,
    decoder: OnnxSession,
    tokenizer: Tokenizer,
    manifest: ModelManifest,
    config: CaptionConfig,
    preprocess: ImagePreprocess,
    pixel_input: String,
    encoder_output: String,
    decoder_output: String,
    ids_type: Option<TensorElementType>,
    mask_type: Option<TensorElementType>,
    has_mask: bool,
    resident_mb: u64,
}

#[derive(Clone)]
pub struct OrtCaptioner {
    inner: Arc<CaptionInner>,
}

impl std::fmt::Debug for OrtCaptioner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrtCaptioner")
            .field("name", &self.inner.manifest.name)
            .field("provider", &self.inner.encoder.report().provider)
            .finish()
    }
}

pub fn resident_estimate_mb(bytes: u64) -> u64 {
    (bytes.saturating_mul(5) / 4 / (1024 * 1024)).max(1)
}

fn pixel_input(session: &Session, declared: Option<&str>) -> HarnessResult<String> {
    let names = input_names(session);
    if let Some(declared) = declared {
        return names
            .into_iter()
            .find(|name| name == declared)
            .ok_or_else(|| onnx_error(format!("encoder has no input named {declared}"), false));
    }
    if names.len() == 1 {
        return names
            .into_iter()
            .next()
            .ok_or_else(|| onnx_error("encoder declares no inputs", false));
    }
    IMAGE_INPUTS
        .iter()
        .find(|candidate| names.iter().any(|name| name == *candidate))
        .map(|name| name.to_string())
        .ok_or_else(|| {
            onnx_error(
                format!("encoder needs one pixel input; found {names:?}"),
                false,
            )
        })
}

fn check_decoder(session: &Session) -> HarnessResult<bool> {
    let names = input_names(session);
    let mut has_mask = false;
    for name in &names {
        match name.as_str() {
            IDS_INPUT | HIDDEN_INPUT => {}
            HIDDEN_MASK_INPUT => has_mask = true,
            other => {
                return Err(onnx_error(
                    format!("decoder input {other} is not supported; use a decoder exported without past key values"),
                    false,
                ))
            }
        }
    }
    for required in [IDS_INPUT, HIDDEN_INPUT] {
        if !names.iter().any(|name| name == required) {
            return Err(onnx_error(
                format!("decoder needs an input named {required}"),
                false,
            ));
        }
    }
    require_float(session, HIDDEN_INPUT)?;
    Ok(has_mask)
}

impl OrtCaptioner {
    pub fn open(dir: &Path, preference: ProviderPreference) -> HarnessResult<Self> {
        let verified = load_verified(dir, ModelKind::Caption)?;
        let manifest = verified.manifest;
        let preprocess = manifest
            .image
            .clone()
            .ok_or_else(|| HarnessError::invalid("caption manifest has no image preprocessing"))?;
        let config = manifest
            .caption
            .clone()
            .ok_or_else(|| HarnessError::invalid("caption manifest has no caption block"))?;
        let tokenizer = Tokenizer::from_bytes(&verified.tokenizer)
            .map_err(|error| onnx_error(format!("tokenizer.json: {error}"), false))?;
        let (encoder, report) = open_graph(&Graph::file(dir.join(MODEL_FILE)), preference)?;
        let (decoder, decoder_report) =
            open_graph(&Graph::file(dir.join(DECODER_FILE)), preference)?;
        let pixel_input = pixel_input(&encoder, preprocess.input.as_deref())?;
        let encoder_output =
            pick_output(&encoder, config.encoder_output.as_deref(), &ENCODER_OUTPUTS)?;
        let decoder_output =
            pick_output(&decoder, config.decoder_output.as_deref(), &DECODER_OUTPUTS)?;
        let has_mask = check_decoder(&decoder)?;
        let ids_type = input_type(&decoder, IDS_INPUT);
        let mask_type = input_type(&decoder, HIDDEN_MASK_INPUT);
        let resident_mb = resident_estimate_mb(manifest.total_bytes(dir));
        let encoder = OnnxSession::new(encoder, report, file_source(dir, &manifest, MODEL_FILE));
        let decoder = OnnxSession::new(
            decoder,
            decoder_report,
            file_source(dir, &manifest, DECODER_FILE),
        );
        Ok(Self {
            inner: Arc::new(CaptionInner {
                encoder,
                decoder,
                tokenizer,
                config,
                preprocess,
                pixel_input,
                encoder_output,
                decoder_output,
                ids_type,
                mask_type,
                has_mask,
                resident_mb,
                manifest,
            }),
        })
    }

    pub fn manifest(&self) -> &ModelManifest {
        &self.inner.manifest
    }

    pub fn report(&self) -> SessionReport {
        self.inner.decoder.report()
    }

    pub fn caption_blocking(&self, request: &CaptionRequest) -> HarnessResult<Caption> {
        self.inner.caption(request)
    }
}

pub fn argmax_last(logits: &OutputTensor) -> HarnessResult<u32> {
    let shape = shape_usize(&logits.shape);
    let vocab = match shape.as_slice() {
        [1, seq, vocab] if *seq > 0 && *vocab > 0 => *vocab,
        _ => {
            return Err(onnx_error(
                format!(
                    "decoder logits shape {:?} is not [1, seq, vocab]",
                    logits.shape
                ),
                false,
            ))
        }
    };
    if logits.data.len() < vocab {
        return Err(onnx_error("decoder returned truncated logits", false));
    }
    let row = &logits.data[logits.data.len() - vocab..];
    let mut best: Option<(usize, f32)> = None;
    for (index, value) in row.iter().enumerate() {
        if !value.is_finite() {
            return Err(HarnessError::ModelOutput {
                detail: "decoder produced non-finite logits".into(),
            });
        }
        if best.is_none_or(|(_, top)| *value > top) {
            best = Some((index, *value));
        }
    }
    best.and_then(|(index, _)| u32::try_from(index).ok())
        .ok_or_else(|| onnx_error("decoder returned empty logits", false))
}

impl CaptionInner {
    fn caption(&self, request: &CaptionRequest) -> HarnessResult<Caption> {
        let limit = request
            .max_tokens
            .unwrap_or(self.manifest.max_length)
            .clamp(1, self.manifest.max_length);
        let pixels = preprocess(std::slice::from_ref(&request.image), &self.preprocess)?;
        let shape = pixels.shape().to_vec();
        let encoded = run_inputs(
            &self.encoder,
            || {
                Ok(vec![(
                    self.pixel_input.clone(),
                    float_input(shape.clone(), pixels.data.clone())?,
                )])
            },
            &self.encoder_output,
        )?;
        let hidden_shape = shape_usize(&encoded.shape);
        let hidden_seq = match hidden_shape.as_slice() {
            [1, seq, hidden] if *seq > 0 && *hidden > 0 => *seq,
            _ => {
                return Err(onnx_error(
                    format!(
                        "encoder output shape {:?} is not [1, seq, hidden]",
                        encoded.shape
                    ),
                    false,
                ))
            }
        };
        let mut ids: Vec<i64> = vec![i64::from(self.config.decoder_start_token_id)];
        let mut generated: Vec<u32> = Vec::new();
        for _ in 0..limit {
            let build = || -> HarnessResult<Inputs> {
                let mut inputs: Inputs = vec![
                    (
                        IDS_INPUT.to_string(),
                        integer_input(vec![1, ids.len()], &ids, self.ids_type)?,
                    ),
                    (
                        HIDDEN_INPUT.to_string(),
                        float_input(hidden_shape.clone(), encoded.data.clone())?,
                    ),
                ];
                if self.has_mask {
                    inputs.push((
                        HIDDEN_MASK_INPUT.to_string(),
                        integer_input(vec![1, hidden_seq], &vec![1; hidden_seq], self.mask_type)?,
                    ));
                }
                Ok(inputs)
            };
            let logits = run_inputs(&self.decoder, build, &self.decoder_output)?;
            let next = argmax_last(&logits)?;
            if next == self.config.eos_token_id {
                break;
            }
            generated.push(next);
            ids.push(i64::from(next));
        }
        let text = self
            .tokenizer
            .decode(&generated, true)
            .map_err(|error| onnx_error(format!("caption decode: {error}"), false))?;
        Ok(Caption {
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            model_id: caption_model_id(&self.manifest.name),
            tokens: generated.len(),
            provider: self.decoder.report().provider,
        })
    }
}

pub fn file_source(dir: &Path, manifest: &ModelManifest, file: &str) -> GraphSource {
    GraphSource {
        path: dir.join(file),
        sha256: manifest.digest_of(file).unwrap_or_default().to_string(),
        external: true,
    }
}

pub fn caption_model_id(name: &str) -> String {
    format!("onnx-caption:{name}")
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> HarnessResult<T> + Send + 'static,
) -> HarnessResult<T> {
    lattice_base::resource::tasks::spawn_cpu(
        "onnx.caption",
        lattice_base::resource::WorkClass::current_or(
            lattice_base::resource::WorkClass::Foreground,
        ),
        work,
    )
    .await
    .map_err(|error| HarnessError::internal(format!("onnx caption task: {error}")))?
}

impl ImageCaptioner for OrtCaptioner {
    fn model_id(&self) -> String {
        caption_model_id(&self.inner.manifest.name)
    }

    fn provider(&self) -> String {
        self.inner.decoder.report().provider
    }

    fn resident_mb(&self) -> u64 {
        self.inner.resident_mb
    }

    fn caption(&self, request: CaptionRequest) -> BoxFuture<'_, HarnessResult<Caption>> {
        Box::pin(async move {
            let inner = Arc::clone(&self.inner);
            blocking(move || inner.caption(&request)).await
        })
    }
}
