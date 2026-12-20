use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::assets::sha256_file;
use crate::runtime::providers::EnvLookup;

const PIN_JSON: &str = include_str!("../../../data/llama_server_pin.json");
pub const ENGINE_DIR_ENV: &str = "LATTICEAI_ENGINE_DIR";
const MANIFEST: &str = "manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LlamaServerPin {
    pub schema: String,
    pub repository: String,
    pub revision: String,
    pub build: u32,
    pub manifest_schema: String,
}

impl LlamaServerPin {
    pub fn short_revision(&self) -> &str {
        self.revision.get(..9).unwrap_or(&self.revision)
    }

    pub fn matches_version(&self, version: &str) -> bool {
        version
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|token| token.len() >= 7 && self.revision.starts_with(&token.to_ascii_lowercase()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BuildManifest {
    pub schema: String,
    pub repository: String,
    pub revision: String,
    pub target: String,
    pub binary: String,
    pub bytes: u64,
    pub sha256: String,
    pub version: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub spec_types: Vec<String>,
}

impl BuildManifest {
    pub fn features(&self) -> super::ServerFeatures {
        super::ServerFeatures::from_options(self.options.iter().cloned())
            .with_description("--spec-type", &self.spec_types.join("|"))
    }
}

pub fn read_manifest(candidate: &PinnedCandidate) -> Result<BuildManifest, PinError> {
    let path = candidate.dir.join(MANIFEST);
    let raw = std::fs::read_to_string(&path).map_err(|error| PinError::Manifest {
        path: path.clone(),
        detail: error.to_string(),
    })?;
    serde_json::from_str(&raw).map_err(|error| PinError::Manifest {
        path,
        detail: error.to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinError {
    Pin(String),
    Manifest { path: PathBuf, detail: String },
    Mismatch { path: PathBuf, detail: String },
}

impl std::fmt::Display for PinError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pin(detail) => write!(formatter, "llama-server pin is unreadable: {detail}"),
            Self::Manifest { path, detail } => {
                write!(
                    formatter,
                    "{}: unreadable build manifest: {detail}",
                    path.display()
                )
            }
            Self::Mismatch { path, detail } => {
                write!(
                    formatter,
                    "{}: pinned build failed verification: {detail}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for PinError {}

pub fn pin() -> Result<LlamaServerPin, PinError> {
    serde_json::from_str(PIN_JSON).map_err(|error| PinError::Pin(error.to_string()))
}

pub fn target_name(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("macos-arm64"),
        ("windows", "x86_64") => Some("windows-x64"),
        ("linux", "x86_64") => Some("linux-x64"),
        _ => None,
    }
}

pub fn engine_root(home: &Path, env: EnvLookup<'_>) -> PathBuf {
    env(ENGINE_DIR_ENV)
        .filter(|value| !value.trim().is_empty())
        .map(|value| PathBuf::from(value.trim()))
        .unwrap_or_else(|| {
            let data = env(lattice_base::paths::DATA_DIR_ENV);
            lattice_base::paths::resolve_data_dir(data.as_deref(), Some(home)).join("engines")
        })
        .join("llama-server")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedCandidate {
    pub dir: PathBuf,
    pub binary: PathBuf,
}

fn binary_name(target: &str) -> &'static str {
    if target.starts_with("windows") {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

pub fn locate(root: &Path, target: &str, pin: &LlamaServerPin) -> Option<PinnedCandidate> {
    let name = binary_name(target);
    let mut found: Vec<(std::time::SystemTime, PinnedCandidate)> =
        std::fs::read_dir(root.join(target).join(&pin.revision))
            .ok()?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let dir = entry.path();
                let manifest = std::fs::metadata(dir.join(MANIFEST)).ok()?;
                let binary = dir.join(name);
                binary.is_file().then_some(())?;
                Some((
                    manifest.modified().unwrap_or(std::time::UNIX_EPOCH),
                    PinnedCandidate { dir, binary },
                ))
            })
            .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.dir.cmp(&b.1.dir)));
    found.pop().map(|(_, candidate)| candidate)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedBuild {
    pub binary: PathBuf,
    pub manifest: BuildManifest,
}

pub fn verify(
    candidate: &PinnedCandidate,
    pin: &LlamaServerPin,
    target: &str,
) -> Result<VerifiedBuild, PinError> {
    let manifest = read_manifest(candidate)?;
    let mismatch = |detail: String| PinError::Mismatch {
        path: candidate.binary.clone(),
        detail,
    };
    let checks = [
        (manifest.schema == pin.manifest_schema, "manifest schema"),
        (manifest.repository == pin.repository, "repository"),
        (manifest.revision == pin.revision, "revision"),
        (manifest.target == target, "target"),
        (manifest.binary == binary_name(target), "binary name"),
        (
            candidate.dir.file_name().and_then(|name| name.to_str())
                == Some(manifest.sha256.as_str()),
            "directory digest",
        ),
    ];
    if let Some((_, field)) = checks.iter().find(|(ok, _)| !ok) {
        return Err(mismatch(format!("{field} does not match the pin")));
    }
    let bytes = std::fs::metadata(&candidate.binary)
        .map_err(|error| mismatch(error.to_string()))?
        .len();
    if bytes != manifest.bytes {
        return Err(mismatch(format!(
            "{bytes} bytes; manifest records {}",
            manifest.bytes
        )));
    }
    let digest = sha256_file(&candidate.binary).map_err(|error| mismatch(error.to_string()))?;
    if digest != manifest.sha256 {
        return Err(mismatch(format!(
            "sha256 {digest}; manifest records {}",
            manifest.sha256
        )));
    }
    Ok(VerifiedBuild {
        binary: candidate.binary.clone(),
        manifest,
    })
}
