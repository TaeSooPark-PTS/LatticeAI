use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::features::ServerFeatures;
use crate::runtime::context_plan::planned_context;
use crate::runtime::providers::EnvLookup;

pub const LOOPBACK: &str = "127.0.0.1";
pub const DRAFT_MAX_TOKENS: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "layers")]
pub enum GpuLayers {
    Auto,
    All,
    Count(u32),
}

impl GpuLayers {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "all" => Some(Self::All),
            other => other.parse().ok().map(Self::Count),
        }
    }

    fn value(self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::All => "all".into(),
            Self::Count(layers) => layers.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlashAttention {
    On,
    Off,
    Auto,
}

impl FlashAttention {
    fn value(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvCacheType {
    F32,
    F16,
    Bf16,
    Q8_0,
    Q5_1,
    Q5_0,
    Q4_1,
    Q4_0,
    Iq4Nl,
}

impl From<lattice_model_manifest::KvDtype> for KvCacheType {
    fn from(dtype: lattice_model_manifest::KvDtype) -> Self {
        match dtype {
            lattice_model_manifest::KvDtype::F16 => Self::F16,
            lattice_model_manifest::KvDtype::Q8_0 => Self::Q8_0,
            lattice_model_manifest::KvDtype::Q4_0 => Self::Q4_0,
        }
    }
}

impl KvCacheType {
    fn value(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F16 => "f16",
            Self::Bf16 => "bf16",
            Self::Q8_0 => "q8_0",
            Self::Q5_1 => "q5_1",
            Self::Q5_0 => "q5_0",
            Self::Q4_1 => "q4_1",
            Self::Q4_0 => "q4_0",
            Self::Iq4Nl => "iq4_nl",
        }
    }

    fn quantized(self) -> bool {
        !matches!(self, Self::F32 | Self::F16 | Self::Bf16)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Speculative {
    Draft {
        model: PathBuf,
        max_tokens: u32,
        min_tokens: u32,
    },
    NgramSimple,
    NgramMod,
    Mtp,
    #[serde(rename = "dflash2")]
    DFlash2 {
        model: PathBuf,
    },
}

pub const DFLASH2_SPEC_TYPE: &str = "draft-dflash2";
const DRAFT_MODEL_FLAGS: [&str; 3] = ["--spec-draft-model", "--model-draft", "-md"];

pub fn supports_dflash2(features: &ServerFeatures) -> bool {
    features.supports("--spec-type")
        && features.mentions(DFLASH2_SPEC_TYPE)
        && features.preferred(&DRAFT_MODEL_FLAGS).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlamaServerPlan {
    pub model_file: PathBuf,
    pub alias: String,
    pub port: u16,
    pub ctx_tokens: u32,
    pub gpu_layers: GpuLayers,
    pub flash_attention: FlashAttention,
    pub cache_type_k: Option<KvCacheType>,
    pub cache_type_v: Option<KvCacheType>,
    #[serde(default)]
    pub mmproj: Option<PathBuf>,
    #[serde(default)]
    pub n_cpu_moe: Option<u32>,
    #[serde(default)]
    pub parallel: Option<u32>,
    #[serde(default)]
    pub speculative: Option<Speculative>,
    #[serde(default)]
    pub lazy_engram_cpu: bool,
    #[serde(default)]
    pub lora: Option<PathBuf>,
    /// A folder in memory where the server may leave and find the prompt of a slot.
    #[serde(default)]
    pub slot_folder: Option<PathBuf>,
}

pub fn is_qwen4_engram_model(model_file: &Path, alias: &str) -> bool {
    let name = model_file
        .file_name()
        .map(|part| part.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    name.contains("qwen4") || alias.to_ascii_lowercase().contains("qwen4")
}

pub fn resolve_lazy_engram(model_file: &Path, alias: &str, env: EnvLookup<'_>) -> bool {
    match env("LATTICEAI_LLAMACPP_LAZY_ENGRAM")
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("0" | "false" | "off" | "no") => false,
        Some("1" | "true" | "on" | "yes") => true,
        _ => is_qwen4_engram_model(model_file, alias),
    }
}

pub fn resolve_lora(detected: Option<PathBuf>, env: EnvLookup<'_>) -> Option<PathBuf> {
    match env("LATTICEAI_LLAMACPP_LORA")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        Some(value) if matches!(value.to_ascii_lowercase().as_str(), "off" | "none" | "0") => None,
        Some(value) => Some(PathBuf::from(value)),
        None => detected,
    }
}

impl LlamaServerPlan {
    pub fn from_environment(
        model_file: PathBuf,
        alias: &str,
        mmproj: Option<PathBuf>,
        ram_gb: f64,
        port: u16,
        env: EnvLookup<'_>,
    ) -> Self {
        let read = |key: &str| env(key).filter(|value| !value.trim().is_empty());
        let lazy_engram_cpu = resolve_lazy_engram(&model_file, alias, env);
        Self {
            model_file,
            alias: alias.to_string(),
            port,
            ctx_tokens: planned_context("llamacpp", ram_gb, env),
            gpu_layers: read("LATTICEAI_LLAMACPP_GPU_LAYERS")
                .and_then(|value| GpuLayers::parse(&value))
                .unwrap_or(GpuLayers::Auto),
            flash_attention: FlashAttention::On,
            cache_type_k: Some(KvCacheType::Q8_0),
            cache_type_v: Some(KvCacheType::Q8_0),
            mmproj,
            n_cpu_moe: read("LATTICEAI_LLAMACPP_N_CPU_MOE")
                .and_then(|value| value.trim().parse().ok()),
            parallel: None,
            speculative: resolve_speculative(None, env),
            lazy_engram_cpu,
            lora: resolve_lora(None, env),
            slot_folder: None,
        }
    }
}

pub fn resolve_speculative(
    planned: Option<Speculative>,
    env: EnvLookup<'_>,
) -> Option<Speculative> {
    let read = |key: &str| env(key).filter(|value| !value.trim().is_empty());
    let choice = match read("LATTICEAI_LLAMACPP_SPECULATIVE")
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("off" | "none") => return None,
        Some("ngram-mod") => Some(Speculative::NgramMod),
        Some("ngram-simple") => Some(Speculative::NgramSimple),
        Some("mtp" | "draft-mtp") => Some(Speculative::Mtp),
        Some("dflash2" | "draft-dflash2") => {
            let drafter = read("LATTICEAI_LLAMACPP_DRAFT_MODEL")
                .map(|model| PathBuf::from(model.trim()))
                .or_else(|| match &planned {
                    Some(Speculative::DFlash2 { model }) => Some(model.clone()),
                    _ => None,
                });
            return drafter
                .map(|model| Speculative::DFlash2 { model })
                .or(planned);
        }
        _ => planned,
    };
    read("LATTICEAI_LLAMACPP_DRAFT_MODEL")
        .map(|model| Speculative::Draft {
            model: PathBuf::from(model.trim()),
            max_tokens: DRAFT_MAX_TOKENS,
            min_tokens: 0,
        })
        .or(choice)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DroppedOption {
    pub option: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledArgs {
    pub args: Vec<String>,
    pub dropped: Vec<DroppedOption>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgsError {
    Unsupported { option: &'static str },
    InvalidPlan { detail: &'static str },
}

impl std::fmt::Display for ArgsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported { option } => write!(
                formatter,
                "this llama-server build does not support {option}, which the plan requires"
            ),
            Self::InvalidPlan { detail } => {
                write!(formatter, "invalid llama-server plan: {detail}")
            }
        }
    }
}

impl std::error::Error for ArgsError {}

struct Emitter<'a> {
    features: &'a ServerFeatures,
    args: Vec<String>,
    dropped: Vec<DroppedOption>,
}

impl Emitter<'_> {
    fn require(
        &mut self,
        option: &'static str,
        aliases: &[&str],
        value: Option<String>,
    ) -> Result<(), ArgsError> {
        let flag = self
            .features
            .preferred(aliases)
            .ok_or(ArgsError::Unsupported { option })?;
        self.args.push(flag.to_string());
        self.args.extend(value);
        Ok(())
    }

    fn optional(&mut self, option: &'static str, aliases: &[&str], value: Option<String>) -> bool {
        match self.features.preferred(aliases) {
            Some(flag) => {
                self.args.push(flag.to_string());
                self.args.extend(value);
                true
            }
            None => {
                self.drop(option, "not supported by this build");
                false
            }
        }
    }

    /// Turns off the copies of earlier prompts that the server would keep in memory by itself: they
    /// count in no plan, and the server offers them to whoever asks next.
    fn keep_no_spare_prompts(&mut self) {
        if let Some(flag) = self.features.preferred(&["--cache-ram", "-cram"]) {
            self.args.extend([flag.to_string(), "0".to_string()]);
        }
    }

    fn drop(&mut self, option: &str, reason: &str) {
        self.dropped.push(DroppedOption {
            option: option.to_string(),
            reason: reason.to_string(),
        });
    }

    fn flash_attention(&mut self, mode: FlashAttention) -> bool {
        let Some(flag) = self.features.preferred(&["--flash-attn", "-fa"]) else {
            self.drop("flash_attention", "not supported by this build");
            return false;
        };
        let switch_only = self
            .features
            .signature(flag)
            .is_some_and(|signature| !signature.contains("on|off"));
        if !switch_only {
            self.args
                .extend([flag.to_string(), mode.value().to_string()]);
            return mode != FlashAttention::Off;
        }
        if mode == FlashAttention::On {
            self.args.push(flag.to_string());
            return true;
        }
        if mode == FlashAttention::Auto {
            self.drop(
                "flash_attention",
                "this build only has an on switch, so auto stays off",
            );
        }
        false
    }

    fn speculative(&mut self, speculative: &Speculative) -> Result<(), ArgsError> {
        let spec_type = |kind: &str| -> Vec<String> { vec!["--spec-type".into(), kind.into()] };
        match speculative {
            Speculative::Draft {
                model,
                max_tokens,
                min_tokens,
            } => {
                if min_tokens > max_tokens || *max_tokens == 0 {
                    return Err(ArgsError::InvalidPlan {
                        detail: "draft token bounds must satisfy 0 <= min <= max and max > 0",
                    });
                }
                let model_flag = self.features.preferred(&DRAFT_MODEL_FLAGS);
                let max_flag = self
                    .features
                    .preferred(&["--spec-draft-n-max", "--draft-max"]);
                let min_flag = self
                    .features
                    .preferred(&["--spec-draft-n-min", "--draft-min"]);
                match (model_flag, max_flag, min_flag) {
                    (Some(model_flag), Some(max_flag), Some(min_flag)) => {
                        self.args.extend([
                            model_flag.to_string(),
                            model.to_string_lossy().into_owned(),
                            max_flag.to_string(),
                            max_tokens.to_string(),
                            min_flag.to_string(),
                            min_tokens.to_string(),
                        ]);
                    }
                    _ => self.drop(
                        "speculative.draft",
                        "draft-model decoding is not supported by this build",
                    ),
                }
            }
            Speculative::DFlash2 { model } => match self.features.preferred(&DRAFT_MODEL_FLAGS) {
                Some(model_flag) if supports_dflash2(self.features) => {
                    self.args.extend(spec_type(DFLASH2_SPEC_TYPE));
                    self.args
                        .extend([model_flag.to_string(), model.to_string_lossy().into_owned()]);
                }
                _ => self.drop(
                    "speculative.dflash2",
                    "this build does not offer --spec-type draft-dflash2 with a draft model flag",
                ),
            },
            Speculative::NgramSimple | Speculative::NgramMod | Speculative::Mtp => {
                let kind = match speculative {
                    Speculative::NgramSimple => "ngram-simple",
                    Speculative::NgramMod => "ngram-mod",
                    _ => "draft-mtp",
                };
                if self.features.supports("--spec-type") {
                    self.args.extend(spec_type(kind));
                } else {
                    self.drop(
                        "speculative.spec_type",
                        "--spec-type is not supported by this build",
                    );
                }
            }
        }
        Ok(())
    }
}

pub fn compile(
    plan: &LlamaServerPlan,
    features: &ServerFeatures,
) -> Result<CompiledArgs, ArgsError> {
    if plan.alias.trim().is_empty() {
        return Err(ArgsError::InvalidPlan {
            detail: "a served model alias is required",
        });
    }
    if plan.port == 0 {
        return Err(ArgsError::InvalidPlan {
            detail: "a concrete loopback port is required",
        });
    }
    if plan.ctx_tokens == 0 {
        return Err(ArgsError::InvalidPlan {
            detail: "the context size must be positive",
        });
    }
    if !features.supports("--api-key") {
        return Err(ArgsError::Unsupported { option: "api_key" });
    }
    let mut out = Emitter {
        features,
        args: Vec::new(),
        dropped: Vec::new(),
    };
    out.require(
        "model",
        &["--model", "-m"],
        Some(plan.model_file.to_string_lossy().into_owned()),
    )?;
    out.require("alias", &["--alias", "-a"], Some(plan.alias.clone()))?;
    out.require("host", &["--host"], Some(LOOPBACK.into()))?;
    out.require("port", &["--port"], Some(plan.port.to_string()))?;
    out.require(
        "ctx_tokens",
        &["--ctx-size", "-c"],
        Some(plan.ctx_tokens.to_string()),
    )?;
    out.optional(
        "gpu_layers",
        &["--n-gpu-layers", "--gpu-layers", "-ngl"],
        Some(plan.gpu_layers.value()),
    );
    let flash_on = out.flash_attention(plan.flash_attention);
    if let Some(kind) = plan.cache_type_k {
        out.optional(
            "cache_type_k",
            &["--cache-type-k", "-ctk"],
            Some(kind.value().into()),
        );
    }
    if let Some(kind) = plan.cache_type_v {
        if kind.quantized() && !flash_on {
            out.drop(
                "cache_type_v",
                "a quantized V cache requires flash attention",
            );
        } else {
            out.optional(
                "cache_type_v",
                &["--cache-type-v", "-ctv"],
                Some(kind.value().into()),
            );
        }
    }
    if let Some(mmproj) = &plan.mmproj {
        out.require(
            "mmproj",
            &["--mmproj", "-mm"],
            Some(mmproj.to_string_lossy().into_owned()),
        )?;
    }
    if let Some(layers) = plan.n_cpu_moe {
        out.require(
            "n_cpu_moe",
            &["--n-cpu-moe", "-ncmoe"],
            Some(layers.to_string()),
        )?;
    }
    if let Some(slots) = plan.parallel {
        out.optional("parallel", &["--parallel", "-np"], Some(slots.to_string()));
    }
    out.keep_no_spare_prompts();
    if let Some(speculative) = &plan.speculative {
        out.speculative(speculative)?;
    }
    if plan.lazy_engram_cpu {
        out.optional("load_mode", &["--load-mode", "-lm"], Some("mmap".into()));
        out.optional("lazy_mode", &["--lazy-mode", "-lzm"], Some("on".into()));
        out.optional(
            "override_tensor",
            &["--override-tensor", "-ot"],
            Some("per_layer_token_embd=CPU".into()),
        );
    }
    if let Some(lora) = &plan.lora {
        out.optional(
            "lora",
            &["--lora"],
            Some(lora.to_string_lossy().into_owned()),
        );
    }
    if let Some(folder) = &plan.slot_folder {
        out.optional(
            "slot_folder",
            &["--slot-save-path"],
            Some(folder.to_string_lossy().into_owned()),
        );
    }
    out.optional("jinja", &["--jinja"], None);
    out.optional("offline", &["--offline"], None);
    out.optional("no_ui", &["--no-ui", "--no-webui"], None);
    Ok(CompiledArgs {
        args: out.args,
        dropped: out.dropped,
    })
}
