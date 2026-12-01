use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MANIFEST_FILE: &str = "manifest.json";
pub const MODEL_FILE: &str = "model.onnx";
pub const TOKENIZER_FILE: &str = "tokenizer.json";
pub const MAX_NAME_LEN: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    Embedding,
    Reranker,
}

impl ModelKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Embedding => "embedding",
            Self::Reranker => "reranker",
        }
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
        if self.kind == ModelKind::Embedding && self.dimensions == 0 {
            return Err(HarnessError::invalid(
                "embedding models must declare positive dimensions",
            ));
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
        for required in [MODEL_FILE, TOKENIZER_FILE] {
            if !seen.contains(required) {
                return Err(HarnessError::invalid(format!(
                    "model manifest must list {required}"
                )));
            }
        }
        Ok(())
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
    pub tokenizer: Vec<u8>,
}

impl VerifiedModel {
    pub fn has_external_data(&self) -> bool {
        self.manifest
            .files
            .iter()
            .any(|file| file.path != MODEL_FILE && file.path != TOKENIZER_FILE)
    }

    pub fn model_path(&self) -> PathBuf {
        self.dir.join(MODEL_FILE)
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
    let mut tokenizer = Vec::new();
    for file in &manifest.files {
        if file.path == MODEL_FILE {
            model = read_verified(dir, file)?;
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
        tokenizer,
    })
}
