use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use super::{
    scan_sibling_assets, ArchSpec, ArtifactFormat, BytesByClass, LayerKind, ManifestError,
    ModelManifest, MoeSpec, TemplateSource, TokenizerFacts,
};

const GGUF_MAGIC: &[u8; 4] = b"GGUF";
const MAX_KV_COUNT: u64 = 65_536;
const MAX_TENSOR_COUNT: u64 = 262_144;
const MAX_STRING_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ARRAY_LEN: u64 = 1_048_576;
const MAX_TENSOR_DIMS: u32 = 8;
const PROJECTOR_TYPE_KEY: &str = "clip.vision.projector_type";
const LEGACY_PROJECTOR_TYPE_KEY: &str = "clip.projector_type";
const DEFAULT_SWA_PATTERN: u32 = 6;

#[derive(Debug, Clone)]
enum GgufValue {
    U32(u32),
    I32(i32),
    U64(u64),
    Bool(bool),
    String(String),
    U32Array(Vec<u32>),
    Other,
}

impl GgufValue {
    fn as_u32(&self) -> Option<u32> {
        match *self {
            Self::U32(v) => Some(v),
            Self::I32(v) if v >= 0 => u32::try_from(v).ok(),
            Self::U64(v) => u32::try_from(v).ok(),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Bool(v) => Some(v),
            _ => None,
        }
    }

    fn as_u32_bool(&self) -> Option<u32> {
        self.as_bool().map(u32::from).or_else(|| self.as_u32())
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

struct Reader<R> {
    inner: R,
}

impl<R: Read> Reader<R> {
    fn read_u8(&mut self) -> Result<u8, ManifestError> {
        let mut buf = [0u8; 1];
        self.inner
            .read_exact(&mut buf)
            .map_err(|e| ManifestError::InvalidHeader(format!("unexpected eof reading u8: {e}")))?;
        Ok(buf[0])
    }

    fn read_u16(&mut self) -> Result<u16, ManifestError> {
        let mut buf = [0u8; 2];
        self.inner.read_exact(&mut buf).map_err(|e| {
            ManifestError::InvalidHeader(format!("unexpected eof reading u16: {e}"))
        })?;
        Ok(u16::from_le_bytes(buf))
    }

    fn read_u32(&mut self) -> Result<u32, ManifestError> {
        let mut buf = [0u8; 4];
        self.inner.read_exact(&mut buf).map_err(|e| {
            ManifestError::InvalidHeader(format!("unexpected eof reading u32: {e}"))
        })?;
        Ok(u32::from_le_bytes(buf))
    }

    fn read_i32(&mut self) -> Result<i32, ManifestError> {
        let mut buf = [0u8; 4];
        self.inner.read_exact(&mut buf).map_err(|e| {
            ManifestError::InvalidHeader(format!("unexpected eof reading i32: {e}"))
        })?;
        Ok(i32::from_le_bytes(buf))
    }

    fn read_u64(&mut self) -> Result<u64, ManifestError> {
        let mut buf = [0u8; 8];
        self.inner.read_exact(&mut buf).map_err(|e| {
            ManifestError::InvalidHeader(format!("unexpected eof reading u64: {e}"))
        })?;
        Ok(u64::from_le_bytes(buf))
    }

    fn read_f32(&mut self) -> Result<f32, ManifestError> {
        let mut buf = [0u8; 4];
        self.inner.read_exact(&mut buf).map_err(|e| {
            ManifestError::InvalidHeader(format!("unexpected eof reading f32: {e}"))
        })?;
        Ok(f32::from_le_bytes(buf))
    }

    fn skip_bytes(&mut self, len: u64) -> Result<(), ManifestError> {
        let mut limited = self.inner.by_ref().take(len);
        let copied = std::io::copy(&mut limited, &mut std::io::sink()).map_err(|e| {
            ManifestError::InvalidHeader(format!("unexpected eof skipping bytes: {e}"))
        })?;
        if copied != len {
            return Err(ManifestError::InvalidHeader(
                "truncated gguf payload while skipping".into(),
            ));
        }
        Ok(())
    }

    fn read_string(&mut self, keep: bool) -> Result<String, ManifestError> {
        let len = self.read_u64()?;
        if len > MAX_STRING_BYTES {
            return Err(ManifestError::LimitExceeded(format!(
                "gguf string length {len} exceeds {MAX_STRING_BYTES}"
            )));
        }
        if !keep {
            self.skip_bytes(len)?;
            return Ok(String::new());
        }
        let len_usize = usize::try_from(len)
            .map_err(|_| ManifestError::LimitExceeded("string length overflow".into()))?;
        let mut buf = vec![0u8; len_usize];
        self.inner.read_exact(&mut buf).map_err(|e| {
            ManifestError::InvalidHeader(format!("unexpected eof reading string: {e}"))
        })?;
        String::from_utf8(buf)
            .map_err(|_| ManifestError::InvalidHeader("non-utf8 gguf string".into()))
    }

    fn read_value(&mut self, value_type: u32, keep_key: bool) -> Result<GgufValue, ManifestError> {
        match value_type {
            0 => Ok(GgufValue::U32(u32::from(self.read_u8()?))),
            1 => Ok(GgufValue::I32(i32::from(self.read_u8()? as i8))),
            2 => Ok(GgufValue::U32(u32::from(self.read_u16()?))),
            3 => Ok(GgufValue::I32(i32::from(self.read_u16()? as i16))),
            4 => Ok(GgufValue::U32(self.read_u32()?)),
            5 => Ok(GgufValue::I32(self.read_i32()?)),
            6 => {
                let _ = self.read_f32()?;
                Ok(GgufValue::Other)
            }
            7 => Ok(GgufValue::Bool(self.read_u8()? != 0)),
            8 => {
                let s = self.read_string(keep_key)?;
                Ok(if keep_key {
                    GgufValue::String(s)
                } else {
                    GgufValue::Other
                })
            }
            9 => self.read_array(keep_key),
            10 => Ok(GgufValue::U64(self.read_u64()?)),
            11 => {
                let _ = self.read_u64()?;
                Ok(GgufValue::Other)
            }
            12 => {
                let _ = self.read_u64()?;
                Ok(GgufValue::Other)
            }
            other => Err(ManifestError::InvalidHeader(format!(
                "unknown gguf metadata value type {other}"
            ))),
        }
    }

    fn read_array(&mut self, keep_key: bool) -> Result<GgufValue, ManifestError> {
        let elem_type = self.read_u32()?;
        let count = self.read_u64()?;
        if count > MAX_ARRAY_LEN {
            return Err(ManifestError::LimitExceeded(format!(
                "gguf array length {count} exceeds {MAX_ARRAY_LEN}"
            )));
        }
        if keep_key && is_integral_type(elem_type) {
            let cap = usize::try_from(count)
                .map_err(|_| ManifestError::LimitExceeded("array length overflow".into()))?;
            let mut out = Vec::with_capacity(cap.min(4096));
            for _ in 0..count {
                let value = self.read_value(elem_type, true)?;
                out.push(value.as_u32_bool().unwrap_or(0));
            }
            return Ok(GgufValue::U32Array(out));
        }
        if let Some(elem_size) = fixed_scalar_size(elem_type) {
            let total = count
                .checked_mul(elem_size)
                .ok_or_else(|| ManifestError::LimitExceeded("array byte size overflow".into()))?;
            self.skip_bytes(total)?;
            return Ok(GgufValue::Other);
        }
        for _ in 0..count {
            let _ = self.read_value(elem_type, false)?;
        }
        Ok(GgufValue::Other)
    }
}

const fn is_integral_type(value_type: u32) -> bool {
    matches!(value_type, 0..=5 | 7 | 10)
}

const fn fixed_scalar_size(value_type: u32) -> Option<u64> {
    match value_type {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

const fn ggml_type_block(dtype: u32) -> (u64, u64) {
    match dtype {
        0 => (1, 4),
        1 | 30 => (1, 2),
        2 => (32, 18),
        3 => (32, 20),
        6 => (32, 22),
        7 => (32, 24),
        8 => (32, 34),
        9 => (32, 36),
        10 => (256, 84),
        11 => (256, 110),
        12 => (256, 144),
        13 => (256, 176),
        14 => (256, 210),
        15 => (256, 292),
        16 => (256, 66),
        17 => (256, 74),
        18 => (256, 98),
        19 => (32, 18),
        20 => (256, 136),
        21 => (256, 56),
        22 => (256, 54),
        23 => (256, 110),
        24 => (1, 1),
        25 => (1, 2),
        26 => (1, 4),
        27 => (1, 8),
        28 => (1, 8),
        29 => (256, 62),
        39 => (32, 17),
        _ => (32, 18),
    }
}

fn tensor_byte_size(dims: &[u64], dtype: u32) -> Result<(u64, u64), ManifestError> {
    let mut elements = 1u64;
    for &d in dims {
        elements = elements
            .checked_mul(d)
            .ok_or_else(|| ManifestError::LimitExceeded("tensor element count overflow".into()))?;
    }
    let (block_elems, block_bytes) = ggml_type_block(dtype);
    let blocks = elements.div_ceil(block_elems);
    let bytes = blocks
        .checked_mul(block_bytes)
        .ok_or_else(|| ManifestError::LimitExceeded("tensor byte size overflow".into()))?;
    Ok((elements, bytes))
}

fn should_keep_key(key: &str) -> bool {
    key == "general.architecture"
        || key == "tokenizer.chat_template"
        || key == "tokenizer.ggml.add_bos_token"
        || key == "tokenizer.ggml.bos_token_id"
        || key == "tokenizer.ggml.eos_token_id"
        || key.ends_with(".block_count")
        || key.ends_with(".context_length")
        || key.ends_with(".embedding_length")
        || key.ends_with(".vocab_size")
        || key.ends_with(".attention.head_count")
        || key.ends_with(".attention.head_count_kv")
        || key.ends_with(".attention.key_length")
        || key.ends_with(".attention.sliding_window")
        || key.ends_with(".attention.sliding_window_pattern")
        || key.ends_with(".attention.value_length")
        || key == PROJECTOR_TYPE_KEY
        || key == LEGACY_PROJECTOR_TYPE_KEY
        || key.ends_with(".attention.kv_lora_rank")
        || key.ends_with(".expert_count")
        || key.ends_with(".expert_used_count")
        || key.ends_with(".expert_shared_count")
        || key.ends_with(".expert_feed_forward_length")
        || key.ends_with(".full_attention_interval")
        || key.ends_with(".ssm.state_size")
        || key.ends_with(".ssm.conv_kernel")
        || key.ends_with(".ssm.inner_size")
}

pub fn inspect_file(path: &Path, digest: String) -> Result<ModelManifest, ManifestError> {
    let file =
        File::open(path).map_err(|e| ManifestError::Io(format!("open {}: {e}", path.display())))?;
    let file_size = file
        .metadata()
        .map_err(|e| ManifestError::Io(format!("stat {}: {e}", path.display())))?
        .len();
    let mut manifest = inspect_reader(BufReader::new(file), digest, file_size)?;
    if let Some(dir) = path.parent() {
        let (sib_spec, sib_mod) = scan_sibling_assets(dir);
        manifest.speculative_assets.auxiliary_mtp_paths = sib_spec.auxiliary_mtp_paths;
        manifest.speculative_assets.auxiliary_eagle3_paths = sib_spec.auxiliary_eagle3_paths;
        manifest.speculative_assets.auxiliary_dflash_paths = sib_spec.auxiliary_dflash_paths;
        if sib_mod.has_vision {
            manifest.modality.has_vision = true;
            manifest.modality.mmproj_paths = sib_mod.mmproj_paths;
        }
    }
    Ok(manifest)
}

/// Reads `clip.vision.projector_type` (or the legacy `clip.projector_type`) from a GGUF
/// header without reading tensor data, so callers can check `mmproj` compatibility.
pub fn projector_type(path: &Path) -> Result<Option<String>, ManifestError> {
    let file =
        File::open(path).map_err(|e| ManifestError::Io(format!("open {}: {e}", path.display())))?;
    let mut r = Reader {
        inner: BufReader::new(file),
    };
    let (_, kv) = read_header(&mut r, |key| {
        key == PROJECTOR_TYPE_KEY || key == LEGACY_PROJECTOR_TYPE_KEY
    })?;
    Ok([PROJECTOR_TYPE_KEY, LEGACY_PROJECTOR_TYPE_KEY]
        .iter()
        .find_map(|key| kv.get(*key).and_then(GgufValue::as_str))
        .map(str::to_string))
}

fn read_header<R: Read>(
    r: &mut Reader<R>,
    keep: impl Fn(&str) -> bool,
) -> Result<(u64, BTreeMap<String, GgufValue>), ManifestError> {
    let mut magic = [0u8; 4];
    r.inner
        .read_exact(&mut magic)
        .map_err(|e| ManifestError::InvalidHeader(format!("read magic: {e}")))?;
    if &magic != GGUF_MAGIC {
        return Err(ManifestError::InvalidHeader("bad gguf magic".into()));
    }
    let version = r.read_u32()?;
    if !(2..=3).contains(&version) {
        return Err(ManifestError::InvalidHeader(format!(
            "unsupported gguf version {version}"
        )));
    }
    let tensor_count = r.read_u64()?;
    if tensor_count > MAX_TENSOR_COUNT {
        return Err(ManifestError::LimitExceeded(format!(
            "tensor_count {tensor_count} exceeds {MAX_TENSOR_COUNT}"
        )));
    }
    let kv_count = r.read_u64()?;
    if kv_count > MAX_KV_COUNT {
        return Err(ManifestError::LimitExceeded(format!(
            "metadata_kv_count {kv_count} exceeds {MAX_KV_COUNT}"
        )));
    }

    let mut kv = BTreeMap::new();
    for _ in 0..kv_count {
        let key = r.read_string(true)?;
        let value_type = r.read_u32()?;
        let kept = keep(&key);
        let value = r.read_value(value_type, kept)?;
        if kept {
            kv.insert(key, value);
        }
    }
    Ok((tensor_count, kv))
}

fn sliding_layers(kv: &BTreeMap<String, GgufValue>, arch_name: &str, n_layers: usize) -> Vec<bool> {
    let key = format!("{arch_name}.attention.sliding_window_pattern");
    match kv.get(&key) {
        Some(GgufValue::U32Array(flags)) if !flags.is_empty() => (0..n_layers)
            .map(|i| flags.get(i).is_some_and(|&flag| flag != 0))
            .collect(),
        Some(value) => {
            let period = value
                .as_u32_bool()
                .filter(|&p| p > 1)
                .unwrap_or(DEFAULT_SWA_PATTERN);
            swa_period_layers(period, n_layers)
        }
        None => swa_period_layers(DEFAULT_SWA_PATTERN, n_layers),
    }
}

fn swa_period_layers(period: u32, n_layers: usize) -> Vec<bool> {
    let period = usize::try_from(period.max(1)).unwrap_or(1);
    (0..n_layers).map(|i| i % period != period - 1).collect()
}

pub fn inspect_reader<R: Read>(
    reader: R,
    digest: String,
    fallback_file_bytes: u64,
) -> Result<ModelManifest, ManifestError> {
    let mut r = Reader { inner: reader };
    let (tensor_count, kv) = read_header(&mut r, should_keep_key)?;

    let mut bytes = BytesByClass::default();
    let mut total_elements = 0u64;
    let mut has_mtp_tensors = false;
    let mut has_vision_tensors = false;
    let mut expert_tensor_layers = 0u32;

    for _ in 0..tensor_count {
        let name = r.read_string(true)?;
        let n_dims = r.read_u32()?;
        if n_dims == 0 || n_dims > MAX_TENSOR_DIMS {
            return Err(ManifestError::InvalidHeader(format!(
                "invalid tensor dim count {n_dims} for {name}"
            )));
        }
        let mut dims = Vec::with_capacity(n_dims as usize);
        for _ in 0..n_dims {
            dims.push(r.read_u64()?);
        }
        let dtype = r.read_u32()?;
        let _offset = r.read_u64()?;
        let (elems, tbytes) = tensor_byte_size(&dims, dtype)?;
        total_elements = total_elements.saturating_add(elems);
        bytes.total_weight_bytes = bytes.total_weight_bytes.saturating_add(tbytes);

        if name.contains(".nextn.") || name.starts_with("nextn.") {
            has_mtp_tensors = true;
            bytes.mtp_bytes = bytes.mtp_bytes.saturating_add(tbytes);
        } else if name.starts_with("v.") || name.starts_with("mm.") || name.contains("vision") {
            has_vision_tensors = true;
            bytes.vision_bytes = bytes.vision_bytes.saturating_add(tbytes);
        } else if name.contains("ffn_gate_inp") {
            bytes.router_bytes = bytes.router_bytes.saturating_add(tbytes);
        } else if name.contains("_exps") && !name.contains("_shexp") {
            bytes.expert_bytes = bytes.expert_bytes.saturating_add(tbytes);
            if name.contains("ffn_up_exps") || name.contains("ffn_gate_up_exps") {
                expert_tensor_layers = expert_tensor_layers.saturating_add(1);
            }
        } else if name == "output.weight" || name == "token_embd.weight" {
            bytes.output_bytes = bytes.output_bytes.saturating_add(tbytes);
        } else {
            bytes.shared_bytes = bytes.shared_bytes.saturating_add(tbytes);
        }
    }

    if bytes.total_weight_bytes == 0 {
        bytes.total_weight_bytes = fallback_file_bytes;
        bytes.shared_bytes = fallback_file_bytes;
    }

    let quant_bits_per_weight = if total_elements > 0 {
        (bytes.total_weight_bytes as f64 * 8.0 / total_elements as f64) as f32
    } else {
        4.8
    };

    let arch_name = kv
        .get("general.architecture")
        .and_then(GgufValue::as_str)
        .unwrap_or("unknown")
        .to_string();

    let get_u32 = |suffix: &str| -> Option<u32> {
        let full = format!("{arch_name}.{suffix}");
        kv.get(&full).and_then(GgufValue::as_u32)
    };

    let block_count = get_u32("block_count");
    let arch = match block_count {
        Some(n_layers) if n_layers > 0 && n_layers <= 1024 => {
            let hidden = get_u32("embedding_length").unwrap_or(4096);
            let head_count = get_u32("attention.head_count").unwrap_or(32).max(1);
            let key_dim =
                get_u32("attention.key_length").unwrap_or_else(|| (hidden / head_count).max(64));
            let head_dim = get_u32("attention.value_length")
                .filter(|&v| v > 0 && v != key_dim)
                .map_or(key_dim, |value_dim| {
                    key_dim.saturating_add(value_dim).div_ceil(2)
                });
            let sliding_window = get_u32("attention.sliding_window").filter(|&w| w > 0);
            let kv_lora_rank = get_u32("attention.kv_lora_rank").filter(|&r| r > 0);
            let full_attn_interval = get_u32("full_attention_interval").filter(|&i| i > 1);
            let ssm_state = get_u32("ssm.state_size")
                .unwrap_or(16)
                .saturating_mul(get_u32("ssm.inner_size").unwrap_or(hidden))
                .saturating_mul(2);

            let kv_heads_key = format!("{arch_name}.attention.head_count_kv");
            let kv_heads_per_layer: Vec<u32> = match kv.get(&kv_heads_key) {
                Some(GgufValue::U32Array(arr)) if !arr.is_empty() => arr.clone(),
                Some(val) => vec![val.as_u32().unwrap_or(head_count); n_layers as usize],
                None => vec![head_count; n_layers as usize],
            };

            let swa_layers = sliding_window
                .map(|_| sliding_layers(&kv, &arch_name, n_layers as usize))
                .unwrap_or_default();
            let mut layers = Vec::with_capacity(n_layers as usize);
            for i in 0..n_layers as usize {
                let kv_h = kv_heads_per_layer.get(i).copied().unwrap_or(head_count);
                if let Some(interval) = full_attn_interval {
                    if !((i as u32) + 1).is_multiple_of(interval) {
                        layers.push(LayerKind::Recurrent {
                            state_bytes: ssm_state.max(65_536),
                        });
                        continue;
                    }
                }
                if kv_h == 0 {
                    layers.push(LayerKind::Recurrent {
                        state_bytes: ssm_state.max(65_536),
                    });
                } else if let Some(latent_dim) = kv_lora_rank {
                    layers.push(LayerKind::LatentAttention { latent_dim });
                } else if let Some(window) = sliding_window {
                    if !swa_layers.get(i).copied().unwrap_or(false) {
                        layers.push(LayerKind::FullAttention {
                            kv_heads: u16::try_from(kv_h).unwrap_or(u16::MAX),
                            head_dim: u16::try_from(head_dim).unwrap_or(u16::MAX),
                        });
                    } else {
                        layers.push(LayerKind::SlidingAttention {
                            kv_heads: u16::try_from(kv_h).unwrap_or(u16::MAX),
                            head_dim: u16::try_from(head_dim).unwrap_or(u16::MAX),
                            window,
                        });
                    }
                } else {
                    layers.push(LayerKind::FullAttention {
                        kv_heads: u16::try_from(kv_h).unwrap_or(u16::MAX),
                        head_dim: u16::try_from(head_dim).unwrap_or(u16::MAX),
                    });
                }
            }

            let experts = get_u32("expert_count").unwrap_or(0);
            let active = get_u32("expert_used_count").unwrap_or(0);
            let shared = get_u32("expert_shared_count").unwrap_or(0);
            let moe = if experts > 1 {
                let eff_layers = u64::from(expert_tensor_layers.max(n_layers));
                let per_expert = bytes
                    .expert_bytes
                    .checked_div(eff_layers.saturating_mul(u64::from(experts)))
                    .unwrap_or(0);
                Some(MoeSpec {
                    experts: u16::try_from(experts).unwrap_or(u16::MAX),
                    active: u16::try_from(active.max(1)).unwrap_or(u16::MAX),
                    shared: u16::try_from(shared).unwrap_or(u16::MAX),
                    expert_bytes: u32::try_from(per_expert).unwrap_or(u32::MAX),
                })
            } else {
                None
            };

            let vocab = get_u32("vocab_size").unwrap_or(32_000);
            let trained_context = get_u32("context_length").unwrap_or(8_192);
            ArchSpec {
                architecture: arch_name,
                layers,
                hidden,
                vocab,
                trained_context,
                moe,
                known: true,
            }
        }
        _ => ArchSpec::conservative_fallback(bytes.total_weight_bytes),
    };

    let template = kv
        .get("tokenizer.chat_template")
        .and_then(GgufValue::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| TemplateSource::from_raw(s.to_string()));

    let tokenizer = TokenizerFacts {
        add_bos_token: kv
            .get("tokenizer.ggml.add_bos_token")
            .and_then(GgufValue::as_bool),
        bos_token_id: kv
            .get("tokenizer.ggml.bos_token_id")
            .and_then(GgufValue::as_u32),
        eos_token_id: kv
            .get("tokenizer.ggml.eos_token_id")
            .and_then(GgufValue::as_u32),
        has_thinking_tokens: template
            .as_ref()
            .is_some_and(|t| t.mentions_enable_thinking),
        has_tool_tokens: template.as_ref().is_some_and(|t| t.mentions_tools),
    };

    Ok(ModelManifest {
        digest,
        format: ArtifactFormat::Gguf,
        arch,
        bytes,
        tokenizer,
        template,
        recommended_sampling: None,
        speculative_assets: super::SpeculativeAssets {
            has_mtp_tensors,
            ..super::SpeculativeAssets::default()
        },
        modality: super::ModalityAssets {
            has_vision: has_vision_tensors,
            mmproj_paths: Vec::new(),
        },
        quant_bits_per_weight,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    fn push_kv_u32(buf: &mut Vec<u8>, k: &str, v: u32) {
        push_str(buf, k);
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&v.to_le_bytes());
    }

    fn push_kv_str(buf: &mut Vec<u8>, k: &str, v: &str) {
        push_str(buf, k);
        buf.extend_from_slice(&8u32.to_le_bytes());
        push_str(buf, v);
    }

    fn push_kv_bool(buf: &mut Vec<u8>, k: &str, v: bool) {
        push_str(buf, k);
        buf.extend_from_slice(&7u32.to_le_bytes());
        buf.push(u8::from(v));
    }

    fn push_tensor(buf: &mut Vec<u8>, name: &str, dims: &[u64], dtype: u32) {
        push_str(buf, name);
        buf.extend_from_slice(&(dims.len() as u32).to_le_bytes());
        for d in dims {
            buf.extend_from_slice(&d.to_le_bytes());
        }
        buf.extend_from_slice(&dtype.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
    }

    #[test]
    fn parses_moe_gguf_header_with_mtp_and_template() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&4u64.to_le_bytes());
        buf.extend_from_slice(&9u64.to_le_bytes());

        push_kv_str(&mut buf, "general.architecture", "qwen3moe");
        push_kv_u32(&mut buf, "qwen3moe.block_count", 48);
        push_kv_u32(&mut buf, "qwen3moe.context_length", 131_072);
        push_kv_u32(&mut buf, "qwen3moe.embedding_length", 2048);
        push_kv_u32(&mut buf, "qwen3moe.attention.head_count", 32);
        push_kv_u32(&mut buf, "qwen3moe.attention.head_count_kv", 4);
        push_kv_u32(&mut buf, "qwen3moe.expert_count", 128);
        push_kv_u32(&mut buf, "qwen3moe.expert_used_count", 8);
        push_kv_str(
            &mut buf,
            "tokenizer.chat_template",
            "{% if enable_thinking %}<think>{% endif %}{{ tools }}",
        );

        push_tensor(&mut buf, "blk.0.attn_q.weight", &[2048, 2048], 12);
        push_tensor(&mut buf, "blk.0.ffn_gate_inp.weight", &[2048, 128], 1);
        push_tensor(&mut buf, "blk.0.ffn_up_exps.weight", &[2048, 768, 128], 12);
        push_tensor(&mut buf, "blk.0.nextn.weight", &[2048, 2048], 12);

        let manifest = inspect_reader(Cursor::new(buf), "deadbeef".into(), 0).expect("parse");
        assert_eq!(manifest.format, ArtifactFormat::Gguf);
        assert!(manifest.arch.known);
        assert_eq!(manifest.arch.layer_count(), 48);
        assert_eq!(manifest.arch.trained_context, 131_072);
        let moe = manifest.arch.moe.expect("moe");
        assert_eq!(moe.experts, 128);
        assert_eq!(moe.active, 8);
        assert!(manifest.speculative_assets.has_mtp_tensors);
        assert!(manifest.bytes.expert_bytes > 0);
        assert!(manifest.bytes.router_bytes > 0);
        assert!(manifest.bytes.mtp_bytes > 0);
        let tpl = manifest.template.expect("template");
        assert!(tpl.mentions_enable_thinking);
        assert!(tpl.mentions_tools);
    }

    fn push_kv_bool_array(buf: &mut Vec<u8>, k: &str, values: &[bool]) {
        push_str(buf, k);
        buf.extend_from_slice(&9u32.to_le_bytes());
        buf.extend_from_slice(&7u32.to_le_bytes());
        buf.extend_from_slice(&(values.len() as u64).to_le_bytes());
        buf.extend(values.iter().map(|&v| u8::from(v)));
    }

    fn header(tensors: u64, kvs: u64) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&tensors.to_le_bytes());
        buf.extend_from_slice(&kvs.to_le_bytes());
        buf
    }

    #[test]
    fn parses_muse_glimmer_sliding_window_pattern_and_value_length() {
        let pattern: Vec<bool> = (0..52).map(|i| i % 4 != 3).collect();
        let mut buf = header(0, 10);
        push_kv_str(&mut buf, "general.architecture", "muse-glimmer");
        push_kv_u32(&mut buf, "muse-glimmer.block_count", 52);
        push_kv_u32(&mut buf, "muse-glimmer.context_length", 1_048_576);
        push_kv_u32(&mut buf, "muse-glimmer.embedding_length", 4096);
        push_kv_u32(&mut buf, "muse-glimmer.attention.head_count", 32);
        push_kv_u32(&mut buf, "muse-glimmer.attention.head_count_kv", 2);
        push_kv_u32(&mut buf, "muse-glimmer.attention.key_length", 128);
        push_kv_u32(&mut buf, "muse-glimmer.attention.value_length", 128);
        push_kv_u32(&mut buf, "muse-glimmer.attention.sliding_window", 2048);
        push_kv_bool_array(
            &mut buf,
            "muse-glimmer.attention.sliding_window_pattern",
            &pattern,
        );
        let manifest = inspect_reader(Cursor::new(buf), "m".into(), 1).expect("parse");
        assert_eq!(manifest.arch.architecture, "muse-glimmer");
        assert_eq!(manifest.arch.trained_context, 1_048_576);
        assert_eq!(manifest.arch.layer_count(), 52);
        let sliding = manifest
            .arch
            .layers
            .iter()
            .filter(|layer| {
                matches!(
                    layer,
                    LayerKind::SlidingAttention {
                        kv_heads: 2,
                        head_dim: 128,
                        window: 2048
                    }
                )
            })
            .count();
        assert_eq!(sliding, 39);
        assert_eq!(
            manifest.arch.layers[3],
            LayerKind::FullAttention {
                kv_heads: 2,
                head_dim: 128
            }
        );
        let kv_32k = |ubatch| {
            manifest.arch.kv_bytes(
                32_768,
                crate::KvDtype::F16,
                crate::KvDtype::F16,
                crate::SwaCells::Window { ubatch },
            )
        };
        assert_eq!(kv_32k(0), 494 * 1024 * 1024);
        assert_eq!(kv_32k(512), 513 * 1024 * 1024 + 512 * 1024);
    }

    #[test]
    fn parses_dflash_drafter_header_with_scalar_head_count_kv() {
        let mut buf = header(0, 6);
        push_kv_str(&mut buf, "general.architecture", "dflash");
        push_kv_u32(&mut buf, "dflash.block_count", 5);
        push_kv_u32(&mut buf, "dflash.attention.head_count", 32);
        push_kv_u32(&mut buf, "dflash.attention.head_count_kv", 8);
        push_kv_u32(&mut buf, "dflash.attention.key_length", 128);
        push_kv_u32(&mut buf, "dflash.attention.sliding_window", 2048);
        let manifest = inspect_reader(Cursor::new(buf), "d".into(), 1).expect("parse");
        assert_eq!(manifest.arch.architecture, "dflash");
        assert_eq!(manifest.arch.layer_count(), 5);
        assert!(manifest.arch.layers.iter().all(|layer| matches!(
            layer,
            LayerKind::SlidingAttention {
                kv_heads: 8,
                head_dim: 128,
                window: 2048
            }
        )));
    }

    #[test]
    fn reads_the_mmproj_projector_type_without_tensor_data() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("mmproj-Muse-Glimmer-1.5-30B-INT4.gguf");
        let mut buf = header(1, 2);
        push_kv_str(&mut buf, "general.architecture", "clip");
        push_kv_str(&mut buf, "clip.vision.projector_type", "muse-glimmer-1.5");
        std::fs::write(&path, &buf).expect("write");
        assert_eq!(
            projector_type(&path).expect("read").as_deref(),
            Some("muse-glimmer-1.5")
        );
        assert_eq!(
            crate::gguf_projector_type(&path).as_deref(),
            Some("muse-glimmer-1.5")
        );
        let plain = dir.path().join("plain.gguf");
        std::fs::write(&plain, header(0, 0)).expect("write");
        assert_eq!(projector_type(&plain).expect("read"), None);
        assert_eq!(
            crate::gguf_projector_type(&dir.path().join("missing.gguf")),
            None
        );
    }

    #[test]
    fn rejects_untrusted_gguf_header_exceeding_limits() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&(MAX_TENSOR_COUNT + 1).to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        let err = inspect_reader(Cursor::new(buf), "bad".into(), 0).expect_err("limit");
        assert!(matches!(err, ManifestError::LimitExceeded(_)));

        let mut bad_magic = Vec::new();
        bad_magic.extend_from_slice(b"NOPE");
        assert!(matches!(
            inspect_reader(Cursor::new(bad_magic), "bad".into(), 0),
            Err(ManifestError::InvalidHeader(_))
        ));
    }

    #[test]
    fn reads_add_bos_token_and_unknown_arch_falls_back() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        buf.extend_from_slice(&1u64.to_le_bytes());
        push_kv_bool(&mut buf, "tokenizer.ggml.add_bos_token", false);
        let manifest = inspect_reader(Cursor::new(buf), "d".into(), 4_000_000_000).expect("ok");
        assert!(!manifest.arch.known);
        assert_eq!(manifest.tokenizer.add_bos_token, Some(false));
        assert_eq!(manifest.bytes.total_weight_bytes, 4_000_000_000);
    }
}
