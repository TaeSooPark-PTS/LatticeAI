use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use image::{ImageFormat, RgbImage};
use lattice_harness_api::modality::{GeneratedImage, ImageGenerationRequest, ImageGenerator};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use ort::session::{Session, SessionInputValue};

use super::caption::file_source;
use super::resilient::OnnxSession;
use ort::value::TensorElementType;
use tokenizers::Tokenizer;

use super::caption::resident_estimate_mb;
use super::diffusion::{guide, to_rgb8, EulerSchedule, SeededNormal};
use super::manifest::{
    load_verified, onnx_error, Graph, ModelKind, ModelManifest, TEXT_ENCODER_FILE, UNET_FILE,
    VAE_DECODER_FILE,
};
use super::media_config::GenerationConfig;
use super::session::{
    float_input, input_names, input_rank, input_type, integer_input, open_graph, pick_output,
    require_float, run_inputs, shape_usize, ProviderPreference, SessionReport,
};

pub const MAX_PROMPT_CHARS: usize = 1_000;
pub const TEXT_OUTPUTS: [&str; 2] = ["last_hidden_state", "text_embeds"];
pub const UNET_OUTPUTS: [&str; 2] = ["out_sample", "noise_pred"];
pub const VAE_OUTPUTS: [&str; 1] = ["sample"];
pub const SAMPLE_INPUT: &str = "sample";
pub const TIMESTEP_INPUT: &str = "timestep";
pub const HIDDEN_INPUT: &str = "encoder_hidden_states";
pub const LATENT_INPUT: &str = "latent_sample";
pub const IDS_INPUT: &str = "input_ids";

struct GeneratorInner {
    text_encoder: OnnxSession,
    unet: OnnxSession,
    vae: OnnxSession,
    tokenizer: Tokenizer,
    manifest: ModelManifest,
    config: GenerationConfig,
    ids_type: Option<TensorElementType>,
    timestep_type: Option<TensorElementType>,
    timestep_rank: usize,
    text_output: String,
    unet_output: String,
    vae_output: String,
    resident_mb: u64,
}

#[derive(Clone)]
pub struct OrtImageGenerator {
    inner: Arc<GeneratorInner>,
}

impl std::fmt::Debug for OrtImageGenerator {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrtImageGenerator")
            .field("name", &self.inner.manifest.name)
            .field("provider", &self.inner.unet.report().provider)
            .finish()
    }
}

fn expect_inputs(session: &Session, graph: &str, expected: &[&str]) -> HarnessResult<()> {
    let names = input_names(session);
    for name in &names {
        if !expected.contains(&name.as_str()) {
            return Err(onnx_error(
                format!("{graph} input {name} is not one of {expected:?}"),
                false,
            ));
        }
    }
    for name in expected {
        if !names.iter().any(|found| found == name) {
            return Err(onnx_error(
                format!("{graph} needs an input named {name}"),
                false,
            ));
        }
    }
    Ok(())
}

pub fn image_gen_model_id(name: &str) -> String {
    format!("onnx-image-gen:{name}")
}

impl OrtImageGenerator {
    pub fn open(dir: &Path, preference: ProviderPreference) -> HarnessResult<Self> {
        let verified = load_verified(dir, ModelKind::ImageGen)?;
        let manifest = verified.manifest;
        let config = manifest.generation.clone().ok_or_else(|| {
            HarnessError::invalid("image generation manifest has no generation block")
        })?;
        let tokenizer = Tokenizer::from_bytes(&verified.tokenizer)
            .map_err(|error| onnx_error(format!("tokenizer.json: {error}"), false))?;
        let (text_encoder, report) =
            open_graph(&Graph::file(dir.join(TEXT_ENCODER_FILE)), preference)?;
        let (unet, unet_report) = open_graph(&Graph::file(dir.join(UNET_FILE)), preference)?;
        let (vae, vae_report) = open_graph(&Graph::file(dir.join(VAE_DECODER_FILE)), preference)?;
        expect_inputs(&text_encoder, "text encoder", &[IDS_INPUT])?;
        expect_inputs(&unet, "unet", &[SAMPLE_INPUT, TIMESTEP_INPUT, HIDDEN_INPUT])?;
        expect_inputs(&vae, "vae decoder", &[LATENT_INPUT])?;
        require_float(&unet, SAMPLE_INPUT)?;
        require_float(&unet, HIDDEN_INPUT)?;
        require_float(&vae, LATENT_INPUT)?;
        let text_output = pick_output(&text_encoder, None, &TEXT_OUTPUTS)?;
        let unet_output = pick_output(&unet, None, &UNET_OUTPUTS)?;
        let vae_output = pick_output(&vae, None, &VAE_OUTPUTS)?;
        let ids_type = input_type(&text_encoder, IDS_INPUT);
        let timestep_type = input_type(&unet, TIMESTEP_INPUT);
        let timestep_rank = input_rank(&unet, TIMESTEP_INPUT).unwrap_or(1);
        let resident_mb = resident_estimate_mb(manifest.total_bytes(dir));
        let text_encoder = OnnxSession::new(
            text_encoder,
            report,
            file_source(dir, &manifest, TEXT_ENCODER_FILE),
        );
        let unet = OnnxSession::new(unet, unet_report, file_source(dir, &manifest, UNET_FILE));
        let vae = OnnxSession::new(
            vae,
            vae_report,
            file_source(dir, &manifest, VAE_DECODER_FILE),
        );
        Ok(Self {
            inner: Arc::new(GeneratorInner {
                text_encoder,
                unet,
                vae,
                tokenizer,
                config,
                ids_type,
                timestep_type,
                timestep_rank,
                text_output,
                unet_output,
                vae_output,
                resident_mb,
                manifest,
            }),
        })
    }

    pub fn manifest(&self) -> &ModelManifest {
        &self.inner.manifest
    }

    pub fn report(&self) -> SessionReport {
        self.inner.unet.report()
    }

    pub fn generate_blocking(
        &self,
        request: &ImageGenerationRequest,
    ) -> HarnessResult<GeneratedImage> {
        self.inner.generate(request)
    }
}

pub fn fresh_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0x5EED)
}

pub fn encode_png(rgb: Vec<u8>, width: u32, height: u32) -> HarnessResult<Vec<u8>> {
    let image = RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| HarnessError::internal("generated pixel buffer has the wrong size"))?;
    let mut out = Cursor::new(Vec::new());
    image
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|error| HarnessError::internal(format!("png encode: {error}")))?;
    Ok(out.into_inner())
}

impl GeneratorInner {
    fn token_ids(&self, prompt: &str) -> HarnessResult<Vec<i64>> {
        let length = self.manifest.max_length;
        let encoding = self
            .tokenizer
            .encode(prompt, true)
            .map_err(|error| onnx_error(format!("tokenize: {error}"), false))?;
        let mut ids: Vec<i64> = encoding.get_ids().iter().map(|id| i64::from(*id)).collect();
        if ids.len() > length {
            let last = ids.last().copied();
            ids.truncate(length);
            if let (Some(last), Some(slot)) = (last, ids.last_mut()) {
                *slot = last;
            }
        }
        ids.resize(length, i64::from(self.config.pad_token_id));
        Ok(ids)
    }

    fn embed(&self, prompts: &[&str]) -> HarnessResult<(Vec<usize>, Vec<f32>)> {
        let mut data = Vec::new();
        let mut shape = Vec::new();
        for prompt in prompts {
            let ids = self.token_ids(prompt)?;
            let output = run_inputs(
                &self.text_encoder,
                || {
                    Ok(vec![(
                        IDS_INPUT.to_string(),
                        integer_input(vec![1, ids.len()], &ids, self.ids_type)?,
                    )])
                },
                &self.text_output,
            )?;
            let found = shape_usize(&output.shape);
            if found.len() != 3 || found[0] != 1 {
                return Err(onnx_error(
                    format!(
                        "text encoder output {:?} is not [1, tokens, hidden]",
                        output.shape
                    ),
                    false,
                ));
            }
            shape = found;
            data.extend(output.data);
        }
        if let Some(batch) = shape.first_mut() {
            *batch = prompts.len();
        }
        Ok((shape, data))
    }

    fn timestep(&self, timestep: u32, batch: usize) -> HarnessResult<SessionInputValue<'static>> {
        let shape = if self.timestep_rank == 0 {
            Vec::new()
        } else {
            vec![batch]
        };
        let values = vec![i64::from(timestep); shape.first().copied().unwrap_or(1)];
        integer_input(shape, &values, self.timestep_type)
    }

    fn generate(&self, request: &ImageGenerationRequest) -> HarnessResult<GeneratedImage> {
        let prompt = request.prompt.trim();
        if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT_CHARS {
            return Err(HarnessError::invalid(format!(
                "prompt must be 1..={MAX_PROMPT_CHARS} characters"
            )));
        }
        let width = self.config.resolve_size(request.width)?;
        let height = self.config.resolve_size(request.height.or(request.width))?;
        let steps = self.config.resolve_steps(request.steps)?;
        let seed = request.seed.unwrap_or_else(fresh_seed);
        let guided = self.config.classifier_free();
        let negative = request.negative_prompt.as_deref().unwrap_or("").trim();
        let prompts: Vec<&str> = if guided {
            vec![negative, prompt]
        } else {
            vec![prompt]
        };
        let batch = prompts.len();
        let (hidden_shape, hidden) = self.embed(&prompts)?;
        let factor = self.config.vae_scale_factor;
        let latent_shape = vec![
            1,
            self.config.latent_channels,
            (height / factor) as usize,
            (width / factor) as usize,
        ];
        let count: usize = latent_shape.iter().product();
        let schedule = EulerSchedule::new(&self.config, steps)?;
        let mut latents = SeededNormal::new(seed).fill(count, schedule.init_noise_sigma());
        for (step, timestep) in schedule.timesteps.iter().enumerate() {
            let scale = schedule.input_scale(step);
            let scaled: Vec<f32> = latents.iter().map(|value| value * scale).collect();
            let mut sample = scaled.clone();
            let mut sample_shape = latent_shape.clone();
            if guided {
                sample.extend_from_slice(&scaled);
                sample_shape[0] = batch;
            }
            let output = run_inputs(
                &self.unet,
                || {
                    Ok(vec![
                        (
                            SAMPLE_INPUT.to_string(),
                            float_input(sample_shape.clone(), sample.clone())?,
                        ),
                        (TIMESTEP_INPUT.to_string(), self.timestep(*timestep, batch)?),
                        (
                            HIDDEN_INPUT.to_string(),
                            float_input(hidden_shape.clone(), hidden.clone())?,
                        ),
                    ])
                },
                &self.unet_output,
            )?;
            if output.data.len() != count * batch {
                return Err(onnx_error(
                    format!(
                        "unet output {:?} does not match the latent batch",
                        output.shape
                    ),
                    false,
                ));
            }
            let noise = if guided {
                guide(&output.data, self.config.guidance_scale)
            } else {
                output.data
            };
            schedule.step(step, &mut latents, &noise);
        }
        let inverse = 1.0 / self.config.vae_scaling;
        let scaled_latents: Vec<f32> = latents.iter().map(|value| value * inverse).collect();
        let decoded = run_inputs(
            &self.vae,
            || {
                Ok(vec![(
                    LATENT_INPUT.to_string(),
                    float_input(latent_shape.clone(), scaled_latents.clone())?,
                )])
            },
            &self.vae_output,
        )?;
        let rgb = to_rgb8(&decoded.data, width, height)?;
        Ok(GeneratedImage {
            png: encode_png(rgb, width, height)?,
            width,
            height,
            seed,
            steps,
            model_id: image_gen_model_id(&self.manifest.name),
            provider: self.unet.report().provider,
        })
    }
}

pub fn verify_png(png: &[u8], width: u32, height: u32) -> Vec<String> {
    let image = match image::load_from_memory(png) {
        Ok(image) => image.to_rgb8(),
        Err(error) => return vec![format!("generated image does not decode: {error}")],
    };
    if image.dimensions() != (width, height) {
        return vec![format!(
            "generated image is {:?}, expected {width}x{height}",
            image.dimensions()
        )];
    }
    let count = f64::from(width) * f64::from(height) * 3.0;
    if count == 0.0 {
        return vec!["generated image is empty".to_string()];
    }
    let mean = image
        .as_raw()
        .iter()
        .map(|value| f64::from(*value))
        .sum::<f64>()
        / count;
    let variance = image
        .as_raw()
        .iter()
        .map(|value| (f64::from(*value) - mean).powi(2))
        .sum::<f64>()
        / count;
    if variance < 4.0 {
        return vec!["generated image is a flat colour".to_string()];
    }
    Vec::new()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> HarnessResult<T> + Send + 'static,
) -> HarnessResult<T> {
    lattice_base::resource::tasks::spawn_cpu(
        "onnx.generate",
        lattice_base::resource::WorkClass::current_or(
            lattice_base::resource::WorkClass::Foreground,
        ),
        work,
    )
    .await
    .map_err(|error| HarnessError::internal(format!("onnx generation task: {error}")))?
}

impl ImageGenerator for OrtImageGenerator {
    fn model_id(&self) -> String {
        image_gen_model_id(&self.inner.manifest.name)
    }

    fn provider(&self) -> String {
        self.inner.unet.report().provider
    }

    fn resident_mb(&self) -> u64 {
        self.inner.resident_mb
    }

    fn generate(
        &self,
        request: ImageGenerationRequest,
    ) -> BoxFuture<'_, HarnessResult<GeneratedImage>> {
        Box::pin(async move {
            let inner = Arc::clone(&self.inner);
            blocking(move || inner.generate(&request)).await
        })
    }
}
