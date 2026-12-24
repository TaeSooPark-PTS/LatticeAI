pub mod gguf;
pub mod safetensors;

use std::path::{Path, PathBuf};

use lattice_harness_api::model::SamplingParams;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    Io(String),
    InvalidHeader(String),
    LimitExceeded(String),
    UnsupportedFormat(String),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "manifest io error: {msg}"),
            Self::InvalidHeader(msg) => write!(f, "invalid artifact header: {msg}"),
            Self::LimitExceeded(msg) => write!(f, "artifact header limit exceeded: {msg}"),
            Self::UnsupportedFormat(msg) => write!(f, "unsupported artifact format: {msg}"),
        }
    }
}

impl std::error::Error for ManifestError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactFormat {
    Gguf,
    Safetensors,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvDtype {
    F16,
    Q8_0,
    Q4_0,
}

impl KvDtype {
    pub const fn bits_per_32(self) -> u64 {
        match self {
            Self::F16 => 512,
            Self::Q8_0 => 272,
            Self::Q4_0 => 144,
        }
    }

    pub const fn quality_penalty(self) -> f32 {
        match self {
            Self::F16 => 0.0,
            Self::Q8_0 => 0.01,
            Self::Q4_0 => 0.06,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayerKind {
    FullAttention {
        kv_heads: u16,
        head_dim: u16,
    },
    SlidingAttention {
        kv_heads: u16,
        head_dim: u16,
        window: u32,
    },
    LatentAttention {
        latent_dim: u32,
    },
    Recurrent {
        state_bytes: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoeSpec {
    pub experts: u16,
    pub active: u16,
    pub shared: u16,
    pub expert_bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchSpec {
    pub architecture: String,
    pub layers: Vec<LayerKind>,
    pub hidden: u32,
    pub vocab: u32,
    pub trained_context: u32,
    pub moe: Option<MoeSpec>,
    pub known: bool,
}

/// How many cells the engine keeps for a sliding-window layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwaCells {
    /// Every position, as `--swa-full` does.
    Full,
    /// The window plus one physical batch that is still being evaluated.
    Window { ubatch: u32 },
}

impl ArchSpec {
    pub fn kv_bytes(&self, context: u32, k: KvDtype, v: KvDtype, swa: SwaCells) -> u64 {
        let pair = k.bits_per_32().saturating_add(v.bits_per_32());
        let bits: u64 = self.layers.iter().fold(0u64, |acc, layer| {
            let layer_bits = match *layer {
                LayerKind::FullAttention { kv_heads, head_dim } => u64::from(context)
                    .saturating_mul(u64::from(kv_heads))
                    .saturating_mul(u64::from(head_dim))
                    .saturating_mul(pair),
                LayerKind::SlidingAttention {
                    kv_heads,
                    head_dim,
                    window,
                } => {
                    let effective = match swa {
                        SwaCells::Full => context,
                        SwaCells::Window { ubatch } => {
                            context.min(window.max(1).saturating_add(ubatch))
                        }
                    };
                    u64::from(effective)
                        .saturating_mul(u64::from(kv_heads))
                        .saturating_mul(u64::from(head_dim))
                        .saturating_mul(pair)
                }
                LayerKind::LatentAttention { latent_dim } => u64::from(context)
                    .saturating_mul(u64::from(latent_dim))
                    .saturating_mul(k.bits_per_32()),
                LayerKind::Recurrent { state_bytes } => u64::from(state_bytes).saturating_mul(256),
            };
            acc.saturating_add(layer_bits)
        });
        bits.div_ceil(256)
    }

    pub fn recurrent_state_bytes(&self) -> u64 {
        self.layers
            .iter()
            .map(|layer| match *layer {
                LayerKind::Recurrent { state_bytes } => u64::from(state_bytes),
                _ => 0,
            })
            .fold(0u64, u64::saturating_add)
    }

    pub fn layer_count(&self) -> u32 {
        u32::try_from(self.layers.len()).unwrap_or(u32::MAX)
    }

    pub fn is_hybrid(&self) -> bool {
        self.layers
            .iter()
            .any(|layer| matches!(layer, LayerKind::Recurrent { .. }))
            && self.layers.iter().any(|layer| {
                matches!(
                    layer,
                    LayerKind::FullAttention { .. } | LayerKind::SlidingAttention { .. }
                )
            })
    }

    pub fn conservative_fallback(total_weight_bytes: u64) -> Self {
        let est_layers = if total_weight_bytes > 20_000_000_000 {
            64
        } else if total_weight_bytes > 8_000_000_000 {
            40
        } else {
            32
        };
        Self {
            architecture: "unknown".into(),
            layers: vec![
                LayerKind::FullAttention {
                    kv_heads: 8,
                    head_dim: 128,
                };
                est_layers
            ],
            hidden: 4096,
            vocab: 32_000,
            trained_context: 8_192,
            moe: None,
            known: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BytesByClass {
    pub total_weight_bytes: u64,
    pub shared_bytes: u64,
    pub expert_bytes: u64,
    pub router_bytes: u64,
    pub output_bytes: u64,
    pub mtp_bytes: u64,
    pub vision_bytes: u64,
}

impl BytesByClass {
    pub fn non_expert_bytes(&self) -> u64 {
        self.shared_bytes
            .saturating_add(self.router_bytes)
            .saturating_add(self.output_bytes)
            .saturating_add(self.mtp_bytes)
            .saturating_add(self.vision_bytes)
    }

    pub fn active_token_weight_bytes(&self, moe: Option<MoeSpec>, layer_count: u32) -> u64 {
        match moe {
            Some(spec) if spec.experts > 0 => {
                let per_token_experts = if spec.expert_bytes > 0 {
                    u64::from(layer_count)
                        .saturating_mul(u64::from(spec.active))
                        .saturating_mul(u64::from(spec.expert_bytes))
                } else {
                    self.expert_bytes.saturating_mul(u64::from(spec.active))
                        / u64::from(spec.experts)
                };
                self.non_expert_bytes().saturating_add(per_token_experts)
            }
            _ => self.total_weight_bytes,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenizerFacts {
    pub add_bos_token: Option<bool>,
    pub bos_token_id: Option<u32>,
    pub eos_token_id: Option<u32>,
    pub has_thinking_tokens: bool,
    pub has_tool_tokens: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateSource {
    pub raw: String,
    pub hash: String,
    pub mentions_enable_thinking: bool,
    pub mentions_tools: bool,
}

impl TemplateSource {
    pub fn from_raw(raw: String) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(raw.as_bytes());
        let hash = hex_lower(&hasher.finalize());
        let mentions_enable_thinking = raw.contains("enable_thinking")
            || raw.contains("reasoning_effort")
            || raw.contains("<think>");
        let mentions_tools = raw.contains("tools") || raw.contains("tool_call");
        Self {
            raw,
            hash,
            mentions_enable_thinking,
            mentions_tools,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeculativeAssets {
    pub has_mtp_tensors: bool,
    pub auxiliary_mtp_paths: Vec<PathBuf>,
    pub auxiliary_eagle3_paths: Vec<PathBuf>,
    pub auxiliary_dflash_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModalityAssets {
    pub has_vision: bool,
    pub mmproj_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub digest: String,
    pub format: ArtifactFormat,
    pub arch: ArchSpec,
    pub bytes: BytesByClass,
    pub tokenizer: TokenizerFacts,
    pub template: Option<TemplateSource>,
    pub recommended_sampling: Option<SamplingParams>,
    pub speculative_assets: SpeculativeAssets,
    pub modality: ModalityAssets,
    pub quant_bits_per_weight: f32,
}

pub fn inspect_artifact(
    path: &Path,
    digest: impl Into<String>,
) -> Result<ModelManifest, ManifestError> {
    let digest = digest.into();
    if path.is_dir() {
        return safetensors::inspect_directory(path, digest);
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "gguf" => gguf::inspect_file(path, digest),
        "safetensors" => {
            let parent = path.parent().unwrap_or(path);
            safetensors::inspect_directory(parent, digest)
        }
        _ => Err(ManifestError::UnsupportedFormat(format!(
            "cannot inspect {}",
            path.display()
        ))),
    }
}

/// Returns the `mmproj` projector type declared in a GGUF header, or `None` when the file
/// is unreadable or declares none.
pub fn gguf_projector_type(path: &Path) -> Option<String> {
    gguf::projector_type(path).ok().flatten()
}

pub(crate) fn scan_sibling_assets(dir: &Path) -> (SpeculativeAssets, ModalityAssets) {
    let mut spec = SpeculativeAssets::default();
    let mut modality = ModalityAssets::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (spec, modality);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".gguf") {
            continue;
        }
        if lower.starts_with("mtp-") {
            spec.auxiliary_mtp_paths.push(path);
        } else if lower.starts_with("eagle3-") {
            spec.auxiliary_eagle3_paths.push(path);
        } else if lower.starts_with("dflash-") {
            spec.auxiliary_dflash_paths.push(path);
        } else if lower.starts_with("mmproj-") {
            modality.has_vision = true;
            modality.mmproj_paths.push(path);
        }
    }
    spec.auxiliary_mtp_paths.sort();
    spec.auxiliary_eagle3_paths.sort();
    spec.auxiliary_dflash_paths.sort();
    modality.mmproj_paths.sort();
    (spec, modality)
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_bytes_computes_exact_integer_sizes_for_full_sliding_latent_and_hybrid() {
        let full = ArchSpec {
            architecture: "llama".into(),
            layers: vec![
                LayerKind::FullAttention {
                    kv_heads: 8,
                    head_dim: 128,
                };
                32
            ],
            hidden: 4096,
            vocab: 32_000,
            trained_context: 32_768,
            moe: None,
            known: true,
        };
        assert_eq!(
            full.kv_bytes(
                1024,
                KvDtype::F16,
                KvDtype::F16,
                SwaCells::Window { ubatch: 0 }
            ),
            134_217_728
        );
        let q8 = full.kv_bytes(
            1024,
            KvDtype::Q8_0,
            KvDtype::Q8_0,
            SwaCells::Window { ubatch: 0 },
        );
        assert!(q8 > 67_108_864 && q8 < 80_000_000);

        let hybrid = ArchSpec {
            architecture: "qwen3next".into(),
            layers: vec![
                LayerKind::Recurrent { state_bytes: 65536 },
                LayerKind::Recurrent { state_bytes: 65536 },
                LayerKind::Recurrent { state_bytes: 65536 },
                LayerKind::FullAttention {
                    kv_heads: 8,
                    head_dim: 128,
                },
            ],
            hidden: 4096,
            vocab: 151_936,
            trained_context: 131_072,
            moe: None,
            known: true,
        };
        assert!(hybrid.is_hybrid());
        assert_eq!(hybrid.recurrent_state_bytes(), 3 * 65536);
        let hybrid_kv = hybrid.kv_bytes(
            16_384,
            KvDtype::F16,
            KvDtype::F16,
            SwaCells::Window { ubatch: 0 },
        );
        assert_eq!(hybrid_kv, 67_108_864 + 3 * 65536);

        let swa = ArchSpec {
            architecture: "gemma".into(),
            layers: vec![LayerKind::SlidingAttention {
                kv_heads: 8,
                head_dim: 128,
                window: 1024,
            }],
            hidden: 2048,
            vocab: 256_000,
            trained_context: 32_768,
            moe: None,
            known: true,
        };
        assert_eq!(
            swa.kv_bytes(
                16_384,
                KvDtype::F16,
                KvDtype::F16,
                SwaCells::Window { ubatch: 0 }
            ),
            swa.kv_bytes(
                1024,
                KvDtype::F16,
                KvDtype::F16,
                SwaCells::Window { ubatch: 0 }
            )
        );
        assert_eq!(
            swa.kv_bytes(16_384, KvDtype::F16, KvDtype::F16, SwaCells::Full),
            16 * swa.kv_bytes(
                1024,
                KvDtype::F16,
                KvDtype::F16,
                SwaCells::Window { ubatch: 0 }
            )
        );
    }
}
