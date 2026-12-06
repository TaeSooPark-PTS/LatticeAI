use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use lattice_harness_api::model::load_recommended_sampling;
use serde_json::Value;

use super::{
    ArchSpec, ArtifactFormat, BytesByClass, LayerKind, ManifestError, ModalityAssets,
    ModelManifest, MoeSpec, SpeculativeAssets, TemplateSource, TokenizerFacts,
};

const MAX_SAFETENSORS_HEADER_BYTES: u64 = 64 * 1024 * 1024;

pub fn inspect_directory(dir: &Path, digest: String) -> Result<ModelManifest, ManifestError> {
    let config_path = dir.join("config.json");
    let config: Value = if config_path.is_file() {
        let text = fs::read_to_string(&config_path)
            .map_err(|e| ManifestError::Io(format!("read config.json: {e}")))?;
        serde_json::from_str(&text)
            .map_err(|e| ManifestError::InvalidHeader(format!("invalid config.json: {e}")))?
    } else {
        Value::Null
    };

    let mut bytes = BytesByClass::default();
    let mut total_elements = 0u64;
    let mut shard_count = 0usize;

    if let Ok(entries) = fs::read_dir(dir) {
        let mut shards: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"))
            })
            .collect();
        shards.sort();
        for shard in shards {
            shard_count += 1;
            inspect_safetensors_header(&shard, &mut bytes, &mut total_elements)?;
        }
    }

    if shard_count == 0 && config.is_null() {
        return Err(ManifestError::UnsupportedFormat(format!(
            "no config.json or .safetensors shards in {}",
            dir.display()
        )));
    }

    let text_cfg = config.get("text_config").unwrap_or(&config);
    let has_vision = config.get("vision_config").is_some()
        || config.get("vision_tower").is_some()
        || config.get("image_token_index").is_some()
        || config.get("image_token_id").is_some()
        || dir.join("preprocessor_config.json").is_file()
        || dir.join("processor_config.json").is_file()
        || bytes.vision_bytes > 0;

    let arch = parse_arch_from_config(text_cfg, &bytes);

    let tokenizer_cfg_path = dir.join("tokenizer_config.json");
    let tokenizer_cfg: Value = tokenizer_cfg_path
        .is_file()
        .then(|| fs::read_to_string(&tokenizer_cfg_path).ok())
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);

    let template = tokenizer_cfg
        .get("chat_template")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| TemplateSource::from_raw(s.to_string()));

    let tokenizer = TokenizerFacts {
        add_bos_token: tokenizer_cfg.get("add_bos_token").and_then(Value::as_bool),
        bos_token_id: text_cfg
            .get("bos_token_id")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok()),
        eos_token_id: text_cfg
            .get("eos_token_id")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok()),
        has_thinking_tokens: template
            .as_ref()
            .is_some_and(|t| t.mentions_enable_thinking),
        has_tool_tokens: template.as_ref().is_some_and(|t| t.mentions_tools),
    };

    let recommended_sampling = load_recommended_sampling(dir);
    let quant_bits_per_weight = if let Some(bits) = config
        .get("quantization")
        .and_then(|q| q.get("bits"))
        .and_then(Value::as_f64)
    {
        bits as f32
    } else if total_elements > 0 {
        (bytes.total_weight_bytes as f64 * 8.0 / total_elements as f64) as f32
    } else {
        4.5
    };

    Ok(ModelManifest {
        digest,
        format: ArtifactFormat::Safetensors,
        arch,
        bytes,
        tokenizer,
        template,
        recommended_sampling,
        speculative_assets: SpeculativeAssets::default(),
        modality: ModalityAssets {
            has_vision,
            mmproj_paths: Vec::new(),
        },
        quant_bits_per_weight,
    })
}

fn inspect_safetensors_header(
    path: &Path,
    bytes: &mut BytesByClass,
    total_elements: &mut u64,
) -> Result<(), ManifestError> {
    let mut file =
        File::open(path).map_err(|e| ManifestError::Io(format!("open {}: {e}", path.display())))?;
    let mut len_buf = [0u8; 8];
    file.read_exact(&mut len_buf)
        .map_err(|e| ManifestError::InvalidHeader(format!("read header len: {e}")))?;
    let header_len = u64::from_le_bytes(len_buf);
    if header_len == 0 || header_len > MAX_SAFETENSORS_HEADER_BYTES {
        return Err(ManifestError::LimitExceeded(format!(
            "safetensors header length {header_len} exceeds {MAX_SAFETENSORS_HEADER_BYTES}"
        )));
    }
    let header_usize = usize::try_from(header_len)
        .map_err(|_| ManifestError::LimitExceeded("header length overflow".into()))?;
    let mut raw = vec![0u8; header_usize];
    file.read_exact(&mut raw)
        .map_err(|e| ManifestError::InvalidHeader(format!("read header json: {e}")))?;
    accumulate_header(&raw, bytes, total_elements)
}

pub fn inspect_header_prefix(data: &[u8]) -> Result<(BytesByClass, u64), ManifestError> {
    let (len_bytes, rest) = data
        .split_first_chunk::<8>()
        .ok_or_else(|| ManifestError::InvalidHeader("read header len: short input".into()))?;
    let header_len = u64::from_le_bytes(*len_bytes);
    if header_len == 0 || header_len > MAX_SAFETENSORS_HEADER_BYTES {
        return Err(ManifestError::LimitExceeded(format!(
            "safetensors header length {header_len} exceeds {MAX_SAFETENSORS_HEADER_BYTES}"
        )));
    }
    let raw = usize::try_from(header_len)
        .ok()
        .and_then(|len| rest.get(..len))
        .ok_or_else(|| ManifestError::InvalidHeader("read header json: short input".into()))?;
    let mut bytes = BytesByClass::default();
    let mut total_elements = 0u64;
    accumulate_header(raw, &mut bytes, &mut total_elements)?;
    Ok((bytes, total_elements))
}

pub fn inspect_config(config: &[u8]) -> Result<ArchSpec, ManifestError> {
    let config: Value = serde_json::from_slice(config)
        .map_err(|e| ManifestError::InvalidHeader(format!("invalid config.json: {e}")))?;
    let text_cfg = config.get("text_config").unwrap_or(&config);
    Ok(parse_arch_from_config(text_cfg, &BytesByClass::default()))
}

fn accumulate_header(
    raw: &[u8],
    bytes: &mut BytesByClass,
    total_elements: &mut u64,
) -> Result<(), ManifestError> {
    let doc: Value = serde_json::from_slice(raw)
        .map_err(|e| ManifestError::InvalidHeader(format!("parse safetensors header: {e}")))?;
    let Some(obj) = doc.as_object() else {
        return Err(ManifestError::InvalidHeader(
            "safetensors header must be a json object".into(),
        ));
    };

    for (name, meta) in obj {
        if name == "__metadata__" {
            continue;
        }
        let Some(offsets) = meta.get("data_offsets").and_then(Value::as_array) else {
            continue;
        };
        if offsets.len() != 2 {
            continue;
        }
        let start = offsets[0].as_u64().unwrap_or(0);
        let end = offsets[1].as_u64().unwrap_or(0);
        let tbytes = end.saturating_sub(start);
        let elems = meta
            .get("shape")
            .and_then(Value::as_array)
            .map(|dims| {
                dims.iter()
                    .filter_map(Value::as_u64)
                    .fold(1u64, u64::saturating_mul)
            })
            .unwrap_or(0);
        *total_elements = total_elements.saturating_add(elems);
        bytes.total_weight_bytes = bytes.total_weight_bytes.saturating_add(tbytes);

        let lower = name.to_ascii_lowercase();
        if lower.contains("vision") || lower.contains("visual") || lower.contains("mm_projector") {
            bytes.vision_bytes = bytes.vision_bytes.saturating_add(tbytes);
        } else if lower.contains("router") || lower.contains("mlp.gate.") {
            bytes.router_bytes = bytes.router_bytes.saturating_add(tbytes);
        } else if lower.contains("experts") && !lower.contains("shared_expert") {
            bytes.expert_bytes = bytes.expert_bytes.saturating_add(tbytes);
        } else if lower.contains("lm_head") || lower.contains("embed_tokens") {
            bytes.output_bytes = bytes.output_bytes.saturating_add(tbytes);
        } else {
            bytes.shared_bytes = bytes.shared_bytes.saturating_add(tbytes);
        }
    }
    Ok(())
}

fn parse_arch_from_config(cfg: &Value, bytes: &BytesByClass) -> ArchSpec {
    let Some(n_layers) = cfg
        .get("num_hidden_layers")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0 && v <= 1024)
    else {
        return ArchSpec::conservative_fallback(bytes.total_weight_bytes);
    };

    let architecture = cfg
        .get("model_type")
        .and_then(Value::as_str)
        .unwrap_or("safetensors")
        .to_string();
    let hidden = cfg
        .get("hidden_size")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(4096);
    let vocab = cfg
        .get("vocab_size")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(32_000);
    let trained_context = cfg
        .get("max_position_embeddings")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(8_192);
    let attn_heads = cfg
        .get("num_attention_heads")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(32)
        .max(1);
    let kv_heads = cfg
        .get("num_key_value_heads")
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or_else(|| u16::try_from(attn_heads).unwrap_or(32));
    let head_dim = cfg
        .get("head_dim")
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or_else(|| u16::try_from((hidden / attn_heads).max(64)).unwrap_or(128));
    let sliding_window = cfg
        .get("sliding_window")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&w| w > 0);
    let layer_types = cfg.get("layer_types").and_then(Value::as_array);

    let mut layers = Vec::with_capacity(n_layers as usize);
    for i in 0..n_layers as usize {
        let kind_str = layer_types
            .and_then(|arr| arr.get(i))
            .and_then(Value::as_str);
        match kind_str {
            Some("sliding_attention") => layers.push(LayerKind::SlidingAttention {
                kv_heads,
                head_dim,
                window: sliding_window.unwrap_or(4096),
            }),
            Some("linear_attention") | Some("recurrent") | Some("mamba") => {
                layers.push(LayerKind::Recurrent {
                    state_bytes: hidden.saturating_mul(32).max(65_536),
                })
            }
            Some("full_attention") => layers.push(LayerKind::FullAttention { kv_heads, head_dim }),
            _ => {
                if let Some(window) = sliding_window {
                    layers.push(LayerKind::SlidingAttention {
                        kv_heads,
                        head_dim,
                        window,
                    });
                } else {
                    layers.push(LayerKind::FullAttention { kv_heads, head_dim });
                }
            }
        }
    }

    let experts = cfg
        .get("num_experts")
        .or_else(|| cfg.get("num_local_experts"))
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or(0);
    let active = cfg
        .get("num_experts_per_tok")
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or(0);
    let moe = if experts > 1 {
        let denom = u64::from(n_layers)
            .saturating_mul(u64::from(experts))
            .max(1);
        Some(MoeSpec {
            experts,
            active: active.max(1),
            shared: 0,
            expert_bytes: u32::try_from(bytes.expert_bytes / denom).unwrap_or(u32::MAX),
        })
    } else {
        None
    };

    ArchSpec {
        architecture,
        layers,
        hidden,
        vocab,
        trained_context,
        moe,
        known: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inspects_safetensors_directory_with_config_generation_and_header() {
        let dir = tempfile::tempdir().expect("dir");
        fs::write(
            dir.path().join("config.json"),
            json!({
                "model_type": "qwen3_moe",
                "num_hidden_layers": 4,
                "hidden_size": 2048,
                "vocab_size": 151936,
                "num_attention_heads": 16,
                "num_key_value_heads": 4,
                "head_dim": 128,
                "max_position_embeddings": 32768,
                "num_experts": 64,
                "num_experts_per_tok": 8,
                "quantization": {"bits": 4}
            })
            .to_string(),
        )
        .expect("config");
        fs::write(
            dir.path().join("generation_config.json"),
            json!({"temperature": 0.6, "top_p": 0.95, "top_k": 20}).to_string(),
        )
        .expect("gen_cfg");

        let header = json!({
            "model.layers.0.self_attn.q_proj.weight": {
                "dtype": "U32",
                "shape": [2048, 256],
                "data_offsets": [0, 2097152]
            },
            "model.layers.0.mlp.experts.0.up_proj.weight": {
                "dtype": "U32",
                "shape": [2048, 512],
                "data_offsets": [2097152, 6291456]
            }
        })
        .to_string();
        let mut raw = Vec::new();
        raw.extend_from_slice(&(header.len() as u64).to_le_bytes());
        raw.extend_from_slice(header.as_bytes());
        fs::write(dir.path().join("model.safetensors"), raw).expect("shard");

        let manifest = inspect_directory(dir.path(), "sha-st".into()).expect("inspect");
        assert_eq!(manifest.format, ArtifactFormat::Safetensors);
        assert!(manifest.arch.known);
        assert_eq!(manifest.arch.layer_count(), 4);
        assert_eq!(manifest.arch.moe.expect("moe").experts, 64);
        assert_eq!(manifest.bytes.shared_bytes, 2_097_152);
        assert_eq!(manifest.bytes.expert_bytes, 4_194_304);
        assert_eq!(manifest.quant_bits_per_weight, 4.0);
        let samp = manifest.recommended_sampling.expect("sampling");
        assert!((samp.temperature - 0.6).abs() < 1e-5);
        assert_eq!(samp.top_k, Some(20));
    }
}
