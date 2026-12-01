pub mod embedder;
pub mod fixture;
pub mod image;
pub mod manifest;
pub mod reranker;
pub mod session;
pub mod setup;
pub mod vision;

use std::path::{Path, PathBuf};

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

pub use embedder::OrtEmbedder;
pub use image::{preprocess, PixelBatch, MAX_IMAGE_BYTES};
pub use manifest::{
    load_verified, read_manifest, sha256_hex, ImagePreprocess, ManifestFile, ModelKind,
    ModelManifest, Pooling, ResizeMode, MANIFEST_FILE, MODEL_FILE, TEXT_MODEL_FILE, TOKENIZER_FILE,
};
pub use reranker::OrtReranker;
pub use session::{ProviderPreference, SessionReport};
pub use setup::{setup_model, ModelFetcher, ModelSpec, SetupFile, SetupReport};
pub use vision::{OrtVisionEncoder, VisionEncoder};

use manifest::{storage_error, valid_name};

pub const ACTIVE_FILE: &str = "active.json";

pub fn models_root(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("onnx")
}

pub fn model_dir(root: &Path, name: &str) -> HarnessResult<PathBuf> {
    if !valid_name(name) {
        return Err(HarnessError::invalid(format!(
            "invalid model name {name:?}"
        )));
    }
    Ok(root.join(name))
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ActiveModels {
    #[serde(default)]
    pub embedding: Option<String>,
    #[serde(default)]
    pub reranker: Option<String>,
    #[serde(default)]
    pub vision: Option<String>,
}

impl ActiveModels {
    pub fn get(&self, kind: ModelKind) -> Option<&str> {
        match kind {
            ModelKind::Embedding => self.embedding.as_deref(),
            ModelKind::Reranker => self.reranker.as_deref(),
            ModelKind::Vision => self.vision.as_deref(),
        }
    }

    pub fn set(&mut self, kind: ModelKind, name: &str) {
        let slot = match kind {
            ModelKind::Embedding => &mut self.embedding,
            ModelKind::Reranker => &mut self.reranker,
            ModelKind::Vision => &mut self.vision,
        };
        *slot = Some(name.to_string());
    }
}

pub fn read_active(root: &Path) -> HarnessResult<ActiveModels> {
    let path = root.join(ACTIVE_FILE);
    if !path.is_file() {
        return Ok(ActiveModels::default());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| storage_error(&path.display().to_string(), error))?;
    serde_json::from_str(&text)
        .map_err(|error| HarnessError::invalid(format!("{}: {error}", path.display())))
}

pub fn activate(root: &Path, kind: ModelKind, name: &str) -> HarnessResult<ActiveModels> {
    model_dir(root, name)?;
    let mut active = read_active(root)?;
    active.set(kind, name);
    std::fs::create_dir_all(root)
        .map_err(|error| storage_error(&root.display().to_string(), error))?;
    let text = serde_json::to_string_pretty(&active)
        .map_err(|error| HarnessError::internal(format!("active models: {error}")))?;
    let staging = root.join(format!(".{ACTIVE_FILE}.{}", std::process::id()));
    std::fs::write(&staging, text)
        .map_err(|error| storage_error(&staging.display().to_string(), error))?;
    std::fs::rename(&staging, root.join(ACTIVE_FILE))
        .map_err(|error| storage_error(ACTIVE_FILE, error))?;
    Ok(active)
}

pub fn active_dir(data_dir: &Path, kind: ModelKind) -> HarnessResult<PathBuf> {
    let root = models_root(data_dir);
    let active = read_active(&root)?;
    let name = active.get(kind).ok_or_else(|| {
        HarnessError::unsupported(format!(
            "no native {} model is installed under {}",
            kind.slug(),
            root.display()
        ))
    })?;
    model_dir(&root, name)
}
