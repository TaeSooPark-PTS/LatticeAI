use std::path::Path;

use lattice_harness_api::HarnessResult;

use super::fixture::{
    floats, graph_model, int64s, int_attribute, ints_attribute, node, tensor, value_info,
    word_level_tokenizer, Dim, FLOAT, INT64,
};
use super::manifest::{
    sha256_hex, storage_error, ImagePreprocess, ManifestFile, ModelKind, ModelManifest, Pooling,
    DECODER_FILE, MANIFEST_FILE, MODEL_FILE, TEXT_ENCODER_FILE, TOKENIZER_FILE, UNET_FILE,
    VAE_DECODER_FILE,
};
use super::media_config::{CaptionConfig, GenerationConfig};

pub const CAPTION_WORDS: [&str; 4] = ["<s>", "red", "green", "blue"];
pub const CAPTION_START: u32 = 2;
pub const GENERATION_WORDS: [&str; 2] = ["sunrise", "midnight"];

fn caption_encoder() -> Vec<u8> {
    let nodes = [
        node(
            "ReduceMean",
            &["pixel_values"],
            &["pooled"],
            &[
                ints_attribute("axes", &[2, 3]),
                int_attribute("keepdims", 0),
            ],
        ),
        node(
            "Unsqueeze",
            &["pooled", "axis_one"],
            &["last_hidden_state"],
            &[],
        ),
    ];
    let initializers = [tensor("axis_one", &[1], INT64, &int64s(&[1]))];
    let inputs = [value_info(
        "pixel_values",
        FLOAT,
        &[
            Dim::Param("batch"),
            Dim::Value(3),
            Dim::Param("height"),
            Dim::Param("width"),
        ],
    )];
    graph_model(
        &nodes,
        &initializers,
        &inputs,
        value_info(
            "last_hidden_state",
            FLOAT,
            &[Dim::Param("batch"), Dim::Value(1), Dim::Value(3)],
        ),
    )
}

fn caption_decoder() -> Vec<u8> {
    let vocab = CAPTION_WORDS.len() + 2;
    let eos = CAPTION_START as usize;
    let mut table = vec![-20.0_f32; vocab * vocab];
    for row in 0..vocab {
        table[row * vocab + eos] = 20.0;
    }
    let start = eos * vocab;
    table[start..start + vocab].fill(-10.0);
    for colour in 3..vocab {
        table[start + colour] = 0.0;
    }
    let mut colours = vec![0.0_f32; 3 * vocab];
    for channel in 0..3 {
        colours[channel * vocab + 3 + channel] = 5.0;
    }
    let nodes = [
        node("Gather", &["table", "input_ids"], &["token_logits"], &[]),
        node(
            "MatMul",
            &["encoder_hidden_states", "colours"],
            &["colour_logits"],
            &[],
        ),
        node("Add", &["token_logits", "colour_logits"], &["logits"], &[]),
    ];
    let initializers = [
        tensor(
            "table",
            &[vocab as u64, vocab as u64],
            FLOAT,
            &floats(&table),
        ),
        tensor("colours", &[3, vocab as u64], FLOAT, &floats(&colours)),
    ];
    let inputs = [
        value_info(
            "input_ids",
            INT64,
            &[Dim::Param("batch"), Dim::Param("seq")],
        ),
        value_info(
            "encoder_hidden_states",
            FLOAT,
            &[Dim::Param("batch"), Dim::Value(1), Dim::Value(3)],
        ),
    ];
    graph_model(
        &nodes,
        &initializers,
        &inputs,
        value_info(
            "logits",
            FLOAT,
            &[
                Dim::Param("batch"),
                Dim::Param("seq"),
                Dim::Value(vocab as u64),
            ],
        ),
    )
}

fn text_encoder() -> Vec<u8> {
    let vocab = GENERATION_WORDS.len() + 2;
    let table = [0.0_f32, 0.0, 0.0, 0.0, 0.05, 0.05, -0.05, -0.05];
    let nodes = [node(
        "Gather",
        &["table", "input_ids"],
        &["last_hidden_state"],
        &[],
    )];
    let initializers = [tensor("table", &[vocab as u64, 2], FLOAT, &floats(&table))];
    let inputs = [value_info(
        "input_ids",
        INT64,
        &[Dim::Param("batch"), Dim::Param("tokens")],
    )];
    graph_model(
        &nodes,
        &initializers,
        &inputs,
        value_info(
            "last_hidden_state",
            FLOAT,
            &[Dim::Param("batch"), Dim::Param("tokens"), Dim::Value(2)],
        ),
    )
}

fn unet() -> Vec<u8> {
    let nodes = [
        node(
            "ReduceMean",
            &["encoder_hidden_states"],
            &["context"],
            &[
                ints_attribute("axes", &[1, 2]),
                int_attribute("keepdims", 1),
            ],
        ),
        node("Unsqueeze", &["context", "axis_three"], &["context4"], &[]),
        node("Mul", &["sample", "half"], &["halved"], &[]),
        node("Add", &["halved", "context4"], &["mixed"], &[]),
        node(
            "Cast",
            &["timestep"],
            &["timestep_f"],
            &[int_attribute("to", FLOAT)],
        ),
        node(
            "ReduceSum",
            &["timestep_f"],
            &["timestep_sum"],
            &[int_attribute("keepdims", 0)],
        ),
        node("Mul", &["timestep_sum", "zero"], &["timestep_zero"], &[]),
        node("Add", &["mixed", "timestep_zero"], &["out_sample"], &[]),
    ];
    let initializers = [
        tensor("axis_three", &[1], INT64, &int64s(&[3])),
        tensor("half", &[1], FLOAT, &floats(&[0.5])),
        tensor("zero", &[1], FLOAT, &floats(&[0.0])),
    ];
    let latent = [
        Dim::Param("batch"),
        Dim::Param("channels"),
        Dim::Param("height"),
        Dim::Param("width"),
    ];
    let inputs = [
        value_info("sample", FLOAT, &latent),
        value_info("timestep", INT64, &[Dim::Param("steps")]),
        value_info(
            "encoder_hidden_states",
            FLOAT,
            &[Dim::Param("batch"), Dim::Param("tokens"), Dim::Value(2)],
        ),
    ];
    graph_model(
        &nodes,
        &initializers,
        &inputs,
        value_info("out_sample", FLOAT, &latent),
    )
}

fn vae_decoder() -> Vec<u8> {
    let nodes = [node("Tanh", &["latent_sample"], &["sample"], &[])];
    let dims = [
        Dim::Param("batch"),
        Dim::Value(3),
        Dim::Param("height"),
        Dim::Param("width"),
    ];
    let inputs = [value_info("latent_sample", FLOAT, &dims)];
    graph_model(&nodes, &[], &inputs, value_info("sample", FLOAT, &dims))
}

pub fn fixture_generation_config() -> GenerationConfig {
    GenerationConfig {
        latent_channels: 3,
        vae_scale_factor: 1,
        size_multiple: 8,
        vae_scaling: 10.0,
        default_steps: 1,
        max_steps: 2,
        default_size: 8,
        max_size: 16,
        guidance_scale: 0.0,
        pad_token_id: 0,
        ..GenerationConfig::default()
    }
}

pub struct MediaFixture {
    pub name: String,
    pub kind: ModelKind,
    pub files: Vec<(&'static str, Vec<u8>)>,
    pub image: Option<ImagePreprocess>,
    pub caption: Option<CaptionConfig>,
    pub generation: Option<GenerationConfig>,
    pub max_length: usize,
}

impl MediaFixture {
    pub fn caption(name: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: ModelKind::Caption,
            files: vec![
                (MODEL_FILE, caption_encoder()),
                (DECODER_FILE, caption_decoder()),
                (
                    TOKENIZER_FILE,
                    word_level_tokenizer(&CAPTION_WORDS).into_bytes(),
                ),
            ],
            image: Some(ImagePreprocess {
                size: 8,
                ..ImagePreprocess::siglip()
            }),
            caption: Some(CaptionConfig {
                decoder_start_token_id: CAPTION_START,
                eos_token_id: CAPTION_START,
                encoder_output: None,
                decoder_output: None,
            }),
            generation: None,
            max_length: 8,
        }
    }

    pub fn generation(name: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: ModelKind::ImageGen,
            files: vec![
                (TEXT_ENCODER_FILE, text_encoder()),
                (UNET_FILE, unet()),
                (VAE_DECODER_FILE, vae_decoder()),
                (
                    TOKENIZER_FILE,
                    word_level_tokenizer(&GENERATION_WORDS).into_bytes(),
                ),
            ],
            image: None,
            caption: None,
            generation: Some(fixture_generation_config()),
            max_length: 4,
        }
    }

    pub fn manifest(&self) -> ModelManifest {
        ModelManifest {
            name: self.name.clone(),
            kind: self.kind,
            dimensions: 0,
            max_length: self.max_length,
            pooling: Pooling::Mean,
            query_prefix: String::new(),
            document_prefix: String::new(),
            output: None,
            text_output: None,
            image: self.image.clone(),
            caption: self.caption.clone(),
            generation: self.generation.clone(),
            files: self
                .files
                .iter()
                .map(|(path, bytes)| ManifestFile {
                    path: (*path).to_string(),
                    sha256: sha256_hex(bytes),
                })
                .collect(),
        }
    }

    pub fn write(&self, dir: &Path) -> HarnessResult<ModelManifest> {
        let manifest = self.manifest();
        std::fs::create_dir_all(dir).map_err(|error| storage_error("fixture dir", error))?;
        for (name, bytes) in &self.files {
            std::fs::write(dir.join(name), bytes).map_err(|error| storage_error(name, error))?;
        }
        let text = serde_json::to_string_pretty(&manifest)
            .map_err(|error| storage_error(MANIFEST_FILE, error))?;
        std::fs::write(dir.join(MANIFEST_FILE), text)
            .map_err(|error| storage_error(MANIFEST_FILE, error))?;
        Ok(manifest)
    }
}
