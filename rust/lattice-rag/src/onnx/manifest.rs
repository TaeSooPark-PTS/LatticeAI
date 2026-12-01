use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::media_config::{CaptionConfig, GenerationConfig};

pub const MANIFEST_FILE: &str = "manifest.json";
pub const MODEL_FILE: &str = "model.onnx";
pub const TOKENIZER_FILE: &str = "tokenizer.json";
pub const TEXT_MODEL_FILE: &str = "text_model.onnx";
pub const DECODER_FILE: &str = "decoder_model.onnx";
pub const TEXT_ENCODER_FILE: &str = "text_encoder.onnx";
pub const UNET_FILE: &str = "unet.onnx";
pub const VAE_DECODER_FILE: &str = "vae_decoder.onnx";
pub const MAX_NAME_LEN: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    Embedding,
    Reranker,
    Vision,
    Caption,
    ImageGen,
}

impl ModelKind {
    pub const ALL: [ModelKind; 5] = [
        Self::Embedding,
        Self::Reranker,
        Self::Vision,
        Self::Caption,
        Self::ImageGen,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Embedding => "embedding",
            Self::Reranker => "reranker",
            Self::Vision => "vision",
            Self::Caption => "caption",
            Self::ImageGen => "image_gen",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.slug() == raw.trim())
    }

    pub fn streams_from_disk(self) -> bool {
        matches!(self, Self::Caption | Self::ImageGen)
    }

    pub fn needs_image(self) -> bool {
        matches!(self, Self::Vision | Self::Caption)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pooling {
    #[default]
    Mean,
    Cls,
    Pooled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub name: String,
    pub kind: ModelKind,
    #[serde(default)]
    pub dimensions: usize,
    pub max_length: usize,
    #[serde(default)]
    pub pooling: Pooling,
    #[serde(default)]
    pub query_prefix: String,
    #[serde(default)]
    pub document_prefix: String,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub text_output: Option<String>,
    #[serde(default)]
    pub image: Option<ImagePreprocess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<CaptionConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<GenerationConfig>,
    pub files: Vec<ManifestFile>,
}

pub fn onnx_error(detail: impl Into<String>, transient: bool) -> HarnessError {
    HarnessError::backend("onnx", detail, transient)
}

pub fn storage_error(context: &str, error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Storage {
        detail: format!("{context}: {error}"),
    }
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn valid_sha256(digest: &str) -> bool {
    digest.len() == 64 && digest.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

impl ModelManifest {
    pub fn validate(&self) -> HarnessResult<()> {
        if !valid_name(&self.name) {
            return Err(HarnessError::invalid(format!(
                "model name {:?} must be 1-{MAX_NAME_LEN} characters of [A-Za-z0-9._-] and not start with a dot",
                self.name
            )));
        }
        if self.max_length == 0 {
            return Err(HarnessError::invalid("max_length must be positive"));
        }
        if matches!(self.kind, ModelKind::Embedding | ModelKind::Vision) && self.dimensions == 0 {
            return Err(HarnessError::invalid(format!(
                "{} models must declare positive dimensions",
                self.kind.slug()
            )));
        }
        match (&self.image, self.kind.needs_image()) {
            (Some(image), true) => image.validate()?,
            (None, true) => {
                return Err(HarnessError::invalid(format!(
                    "{} models must declare image preprocessing",
                    self.kind.slug()
                )))
            }
            (Some(_), false) => {
                return Err(HarnessError::invalid(format!(
                    "{} models take no image preprocessing",
                    self.kind.slug()
                )))
            }
            (None, false) => {}
        }
        match (&self.caption, self.kind) {
            (Some(caption), ModelKind::Caption) => caption.validate(self.max_length)?,
            (None, ModelKind::Caption) => {
                return Err(HarnessError::invalid(
                    "caption models must declare decoder_start_token_id and eos_token_id",
                ))
            }
            (Some(_), _) => {
                return Err(HarnessError::invalid(
                    "only caption models take a caption block",
                ))
            }
            (None, _) => {}
        }
        match (&self.generation, self.kind) {
            (Some(generation), ModelKind::ImageGen) => generation.validate()?,
            (None, ModelKind::ImageGen) => {
                return Err(HarnessError::invalid(
                    "image generation models must declare a generation block",
                ))
            }
            (Some(_), _) => {
                return Err(HarnessError::invalid(
                    "only image generation models take a generation block",
                ))
            }
            (None, _) => {}
        }
        let mut seen = BTreeSet::new();
        for file in &self.files {
            if !valid_name(&file.path) || file.path == MANIFEST_FILE {
                return Err(HarnessError::invalid(format!(
                    "model file {:?} must be a plain file name",
                    file.path
                )));
            }
            if !valid_sha256(&file.sha256) {
                return Err(HarnessError::invalid(format!(
                    "model file {} needs a lowercase hex SHA-256",
                    file.path
                )));
            }
            if !seen.insert(file.path.as_str()) {
                return Err(HarnessError::invalid(format!(
                    "model file {} is listed twice",
                    file.path
                )));
            }
        }
        for required in self.required_files() {
            if !seen.contains(required) {
                return Err(HarnessError::invalid(format!(
                    "model manifest must list {required}"
                )));
            }
        }
        Ok(())
    }

    pub fn required_files(&self) -> &'static [&'static str] {
        match self.kind {
            ModelKind::Vision => &[MODEL_FILE, TEXT_MODEL_FILE, TOKENIZER_FILE],
            ModelKind::Caption => &[MODEL_FILE, DECODER_FILE, TOKENIZER_FILE],
            ModelKind::ImageGen => &[
                TEXT_ENCODER_FILE,
                UNET_FILE,
                VAE_DECODER_FILE,
                TOKENIZER_FILE,
            ],
            _ => &[MODEL_FILE, TOKENIZER_FILE],
        }
    }

    pub fn total_bytes(&self, dir: &Path) -> u64 {
        self.files
            .iter()
            .filter_map(|file| std::fs::metadata(dir.join(&file.path)).ok())
            .map(|metadata| metadata.len())
            .sum()
    }

    pub fn digest_of(&self, path: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.sha256.as_str())
    }

    pub fn prefix(&self, kind: lattice_harness_api::retrieval::EmbedKind) -> &str {
        match kind {
            lattice_harness_api::retrieval::EmbedKind::Query => &self.query_prefix,
            lattice_harness_api::retrieval::EmbedKind::Document => &self.document_prefix,
        }
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn sha256_file(path: &Path) -> HarnessResult<(String, u64)> {
    let mut file =
        File::open(path).map_err(|error| storage_error(&path.display().to_string(), error))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 16];
    let mut total = 0_u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| storage_error(&path.display().to_string(), error))?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        hasher.update(&buffer[..read]);
    }
    Ok((hex(&hasher.finalize()), total))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

pub fn mismatch(path: &str, expected: &str, found: &str) -> HarnessError {
    onnx_error(
        format!(
            "sha256 mismatch for {path}: expected {expected}, found {found}; the model is refused"
        ),
        false,
    )
}

pub fn read_manifest(dir: &Path) -> HarnessResult<ModelManifest> {
    let path = dir.join(MANIFEST_FILE);
    if !path.is_file() {
        return Err(HarnessError::unsupported(format!(
            "onnx model not installed at {}",
            dir.display()
        )));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| storage_error(&path.display().to_string(), error))?;
    let manifest: ModelManifest = serde_json::from_str(&text)
        .map_err(|error| onnx_error(format!("{}: {error}", path.display()), false))?;
    manifest.validate()?;
    Ok(manifest)
}

pub struct VerifiedModel {
    pub dir: PathBuf,
    pub manifest: ModelManifest,
    pub model: Vec<u8>,
    pub text_model: Vec<u8>,
    pub tokenizer: Vec<u8>,
}

impl VerifiedModel {
    pub fn has_external_data(&self) -> bool {
        self.manifest.files.iter().any(|file| {
            ![MODEL_FILE, TEXT_MODEL_FILE, TOKENIZER_FILE].contains(&file.path.as_str())
        })
    }

    pub fn model_path(&self) -> PathBuf {
        self.dir.join(MODEL_FILE)
    }

    pub fn graph(&self) -> Graph<'_> {
        Graph {
            bytes: &self.model,
            path: self.model_path(),
            external: self.has_external_data(),
        }
    }

    pub fn text_graph(&self) -> Graph<'_> {
        Graph {
            bytes: &self.text_model,
            path: self.dir.join(TEXT_MODEL_FILE),
            external: self.has_external_data(),
        }
    }
}

pub struct Graph<'a> {
    pub bytes: &'a [u8],
    pub path: PathBuf,
    pub external: bool,
}

impl Graph<'static> {
    pub fn file(path: PathBuf) -> Self {
        Self {
            bytes: &[],
            path,
            external: true,
        }
    }
}

fn read_verified(dir: &Path, file: &ManifestFile) -> HarnessResult<Vec<u8>> {
    let path = dir.join(&file.path);
    let bytes = std::fs::read(&path).map_err(|error| {
        onnx_error(
            format!("{} is missing or unreadable: {error}", path.display()),
            false,
        )
    })?;
    let found = sha256_hex(&bytes);
    if found != file.sha256 {
        return Err(mismatch(&file.path, &file.sha256, &found));
    }
    Ok(bytes)
}

pub fn load_verified(dir: &Path, kind: ModelKind) -> HarnessResult<VerifiedModel> {
    let manifest = read_manifest(dir)?;
    if manifest.kind != kind {
        return Err(HarnessError::invalid(format!(
            "{} is a {} model, not a {} model",
            manifest.name,
            manifest.kind.slug(),
            kind.slug()
        )));
    }
    let mut model = Vec::new();
    let mut text_model = Vec::new();
    let mut tokenizer = Vec::new();
    for file in &manifest.files {
        if manifest.kind.streams_from_disk() && file.path != TOKENIZER_FILE {
            let (found, _) = sha256_file(&dir.join(&file.path))?;
            if found != file.sha256 {
                return Err(mismatch(&file.path, &file.sha256, &found));
            }
        } else if file.path == MODEL_FILE {
            model = read_verified(dir, file)?;
        } else if file.path == TEXT_MODEL_FILE && manifest.kind == ModelKind::Vision {
            text_model = read_verified(dir, file)?;
        } else if file.path == TOKENIZER_FILE {
            tokenizer = read_verified(dir, file)?;
        } else {
            let path = dir.join(&file.path);
            let (found, _) = sha256_file(&path)?;
            if found != file.sha256 {
                return Err(mismatch(&file.path, &file.sha256, &found));
            }
        }
    }
    Ok(VerifiedModel {
        dir: dir.to_path_buf(),
        manifest,
        model,
        text_model,
        tokenizer,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeMode {
    #[default]
    ShortestEdgeCrop,
    Squash,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImagePreprocess {
    pub size: u32,
    #[serde(default)]
    pub resize: ResizeMode,
    pub mean: [f32; 3],
    pub std: [f32; 3],
    #[serde(default)]
    pub input: Option<String>,
}

impl Eq for ImagePreprocess {}

pub const MAX_IMAGE_SIZE: u32 = 1024;

impl ImagePreprocess {
    pub fn clip() -> Self {
        Self {
            size: 224,
            resize: ResizeMode::ShortestEdgeCrop,
            mean: [0.481_454_66, 0.457_827_5, 0.408_210_73],
            std: [0.268_629_54, 0.261_302_6, 0.275_777_1],
            input: None,
        }
    }

    pub fn siglip() -> Self {
        Self {
            size: 224,
            resize: ResizeMode::Squash,
            mean: [0.5, 0.5, 0.5],
            std: [0.5, 0.5, 0.5],
            input: None,
        }
    }

    pub fn validate(&self) -> HarnessResult<()> {
        if self.size == 0 || self.size > MAX_IMAGE_SIZE {
            return Err(HarnessError::invalid(format!(
                "image size {} must be in 1..={MAX_IMAGE_SIZE}",
                self.size
            )));
        }
        if self
            .std
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
            || self.mean.iter().any(|value| !value.is_finite())
        {
            return Err(HarnessError::invalid(
                "image mean must be finite and std must be finite and positive",
            ));
        }
        Ok(())
    }
}
