use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use lattice_egress::llm_http::ollama;
use lattice_model_manifest::{gguf, safetensors, ModelManifest};
use lattice_sys::HardwareProfile;
use serde_json::Value;

use super::super::fit_launch::{constrain_to_ram, fit_request};
use super::super::fit_planner::{FitEngine, FitPlanner};
use super::super::hf;
use super::super::hf_gguf;
use super::{DiscoveredModel, FitStatus, LocalModelFormat, LocalModelSource, ScanRoot};

const MAX_ENTRIES_PER_ROOT: usize = 4_096;
const MAX_DISCOVERED_MODELS: usize = 512;
const MAX_SAFETENSORS_HEADER_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CONFIG_JSON_BYTES: u64 = 4 * 1024 * 1024;
const INCOMPLETE_SUFFIXES: [&str; 5] = [".incomplete", ".part", ".tmp", ".download", ".crdownload"];

fn has_incomplete_suffix(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    INCOMPLETE_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

fn canonical_within(path: &Path, root: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    canonical.starts_with(root).then_some(canonical)
}

fn parse_split_shard(filename: &str) -> Option<(String, u32, u32)> {
    let stem = filename
        .strip_suffix(".gguf")
        .or_else(|| filename.strip_suffix(".GGUF"))?;
    let (prefix, total_str) = stem.rsplit_once("-of-")?;
    let (base, index_str) = prefix.rsplit_once('-')?;
    if index_str.len() != 5 || total_str.len() != 5 {
        return None;
    }
    if !index_str.bytes().all(|b| b.is_ascii_digit())
        || !total_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let index = index_str.parse::<u32>().ok()?;
    let total = total_str.parse::<u32>().ok()?;
    if total < 2 || index == 0 || index > total {
        return None;
    }
    Some((base.to_string(), index, total))
}

fn gguf_display_name(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model.gguf");
    if let Some((base, _, _)) = parse_split_shard(name) {
        return base;
    }
    name.strip_suffix(".gguf")
        .or_else(|| name.strip_suffix(".GGUF"))
        .unwrap_or(name)
        .to_string()
}

fn mlx_display_name(dir: &Path, source: LocalModelSource) -> String {
    let fallback = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("mlx-model")
        .to_string();
    match source {
        LocalModelSource::HfCache => {
            if let Some(repo_dir) = dir.parent().and_then(Path::parent) {
                if let Some(name) = repo_dir.file_name().and_then(|n| n.to_str()) {
                    if let Some(rest) = name.strip_prefix("models--") {
                        return rest.replacen("--", "/", 1);
                    }
                }
            }
            fallback
        }
        LocalModelSource::Managed => {
            let candidate = if dir
                .parent()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str())
                == Some("revisions")
            {
                dir.parent()
                    .and_then(Path::parent)
                    .and_then(Path::file_name)
                    .and_then(|n| n.to_str())
            } else {
                dir.file_name().and_then(|n| n.to_str())
            };
            candidate
                .map(|name| name.replacen("__", "/", 1))
                .unwrap_or(fallback)
        }
        _ => fallback,
    }
}

fn validate_safetensors_header(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() < 10 {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut len_buf = [0u8; 8];
    if file.read_exact(&mut len_buf).is_err() {
        return false;
    }
    let header_len = u64::from_le_bytes(len_buf);
    if header_len == 0
        || header_len > MAX_SAFETENSORS_HEADER_BYTES
        || header_len.saturating_add(8) > meta.len()
    {
        return false;
    }
    let Ok(header_usize) = usize::try_from(header_len) else {
        return false;
    };
    let mut raw = vec![0u8; header_usize];
    if file.read_exact(&mut raw).is_err() {
        return false;
    }
    serde_json::from_slice::<Value>(&raw).is_ok_and(|value| value.is_object())
}

fn inspect_mlx_dir(
    dir: &Path,
    canonical_root: &Path,
    source: LocalModelSource,
    hw: &HardwareProfile,
    ram_gb: f64,
    budget: u64,
) -> Option<DiscoveredModel> {
    let config_path = dir.join("config.json");
    let canonical_config = canonical_within(&config_path, canonical_root)?;
    let config_meta = fs::metadata(&canonical_config).ok()?;
    if !config_meta.is_file() || config_meta.len() == 0 || config_meta.len() > MAX_CONFIG_JSON_BYTES
    {
        return None;
    }
    let config_text = fs::read_to_string(&canonical_config).ok()?;
    let config_json: Value = serde_json::from_str(&config_text).ok()?;
    let has_model_type = config_json
        .get("model_type")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
        || config_json
            .get("text_config")
            .and_then(|t| t.get("model_type"))
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
    if !has_model_type {
        return None;
    }

    let entries = fs::read_dir(dir).ok()?;
    let mut shards: Vec<(PathBuf, u64)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if has_incomplete_suffix(&name) {
            return None;
        }
        let path = entry.path();
        let is_st = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"));
        if !is_st {
            continue;
        }
        let canonical_shard = canonical_within(&path, canonical_root)?;
        let meta = fs::metadata(&canonical_shard).ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
        shards.push((canonical_shard, meta.len()));
    }
    if shards.is_empty() {
        return None;
    }
    shards.sort();

    let index_path = dir.join("model.safetensors.index.json");
    if index_path.exists() {
        let canonical_index = canonical_within(&index_path, canonical_root)?;
        let index_text = fs::read_to_string(&canonical_index).ok()?;
        let index_json: Value = serde_json::from_str(&index_text).ok()?;
        if let Some(weight_map) = index_json.get("weight_map").and_then(Value::as_object) {
            let mut required: BTreeSet<&str> = BTreeSet::new();
            for shard_name in weight_map.values().filter_map(Value::as_str) {
                if !shard_name.is_empty() {
                    required.insert(shard_name);
                }
            }
            for shard_name in required {
                let shard_path = dir.join(shard_name);
                let canonical_shard = canonical_within(&shard_path, canonical_root)?;
                let meta = fs::metadata(&canonical_shard).ok()?;
                if !meta.is_file() || meta.len() == 0 {
                    return None;
                }
            }
        }
    }

    if !shards
        .iter()
        .all(|(shard_path, _)| validate_safetensors_header(shard_path))
    {
        return None;
    }

    let size_bytes = shards
        .iter()
        .fold(0u64, |acc, (_, len)| acc.saturating_add(*len));
    let canonical_dir = canonical_within(dir, canonical_root)?;
    let path_text = canonical_dir.to_string_lossy().into_owned();
    let manifest = safetensors::inspect_directory(&canonical_dir, String::new()).ok();
    let fit_status = compute_fit_status(
        FitEngine::Mlx,
        manifest.as_ref(),
        size_bytes,
        hw,
        ram_gb,
        budget,
    );

    Some(DiscoveredModel {
        id: format!("local_mlx:{path_text}"),
        display_name: mlx_display_name(&canonical_dir, source),
        format: LocalModelFormat::Mlx,
        engine: "local_mlx".into(),
        path: path_text,
        source,
        size_bytes,
        companion_mmproj: None,
        companion_lora: None,
        companion_dflash: None,
        fit_status,
        is_loaded: false,
    })
}

fn find_gguf_companions(
    dir: &Path,
    primary: &Path,
    canonical_root: &Path,
) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (None, None, None);
    };
    let mut mmprojs: Vec<PathBuf> = Vec::new();
    let mut loras: Vec<PathBuf> = Vec::new();
    let mut dflash_candidates: Vec<PathBuf> = Vec::new();
    let primary_lower = primary
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if has_incomplete_suffix(name) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".gguf") {
            continue;
        }
        let Some(canonical) = canonical_within(&path, canonical_root) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&canonical) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        if lower.starts_with("mmproj-") {
            mmprojs.push(canonical);
        } else if lower.starts_with("dflash-") {
            dflash_candidates.push(canonical);
        } else if hf::is_lora_path(&canonical) {
            loras.push(canonical);
        }
    }
    mmprojs.sort();
    loras.sort();
    dflash_candidates.sort();

    let exact_dflash = format!("dflash-{primary_lower}");
    let dflash = dflash_candidates
        .iter()
        .find(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .as_deref()
                == Some(exact_dflash.as_str())
        })
        .cloned()
        .or_else(|| {
            if dflash_candidates.len() == 1 {
                dflash_candidates.first().cloned()
            } else {
                hf_gguf::companion_dflash(dir, primary)
                    .and_then(|p| canonical_within(&p, canonical_root))
            }
        });

    let mmproj = mmprojs.into_iter().next();
    let lora = loras.into_iter().next();
    (
        mmproj.map(|p| p.to_string_lossy().into_owned()),
        lora.map(|p| p.to_string_lossy().into_owned()),
        dflash.map(|p| p.to_string_lossy().into_owned()),
    )
}

fn aggregate_gguf_size(file: &Path, canonical_root: &Path) -> Option<u64> {
    let canonical = canonical_within(file, canonical_root)?;
    let meta = fs::metadata(&canonical).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let name = file.file_name().and_then(|n| n.to_str())?;
    let Some((base, index, total)) = parse_split_shard(name) else {
        return Some(meta.len());
    };
    if index != 1 {
        return None;
    }
    let parent = file.parent()?;
    let mut sum = 0u64;
    for part in 1..=total {
        let shard_name = format!("{base}-{part:05}-of-{total:05}.gguf");
        let shard_path = parent.join(&shard_name);
        for suffix in INCOMPLETE_SUFFIXES {
            if parent.join(format!("{shard_name}{suffix}")).exists() {
                return None;
            }
        }
        let canonical_shard = canonical_within(&shard_path, canonical_root)?;
        let shard_meta = fs::metadata(&canonical_shard).ok()?;
        if !shard_meta.is_file() || shard_meta.len() == 0 {
            return None;
        }
        sum = sum.saturating_add(shard_meta.len());
    }
    Some(sum)
}

fn inspect_gguf_file(
    file: &Path,
    canonical_root: &Path,
    source: LocalModelSource,
    hw: &HardwareProfile,
    ram_gb: f64,
    budget: u64,
) -> Option<DiscoveredModel> {
    let name = file.file_name().and_then(|n| n.to_str())?;
    if has_incomplete_suffix(name) {
        return None;
    }
    if !name.to_ascii_lowercase().ends_with(".gguf") {
        return None;
    }
    if hf::is_auxiliary_gguf(name) {
        return None;
    }
    let canonical = canonical_within(file, canonical_root)?;
    if hf::is_lora_path(&canonical) {
        return None;
    }
    let total_size = aggregate_gguf_size(file, canonical_root)?;
    let handle = File::open(&canonical).ok()?;
    let manifest = gguf::inspect_reader(BufReader::new(handle), String::new(), total_size).ok()?;
    let (companion_mmproj, companion_lora, companion_dflash) =
        if source == LocalModelSource::Downloads {
            (None, None, None)
        } else if let Some(parent) = file.parent() {
            find_gguf_companions(parent, file, canonical_root)
        } else {
            (None, None, None)
        };
    let fit_status = compute_fit_status(
        FitEngine::LlamaCpp,
        Some(&manifest),
        total_size,
        hw,
        ram_gb,
        budget,
    );
    let path_text = canonical.to_string_lossy().into_owned();
    Some(DiscoveredModel {
        id: format!("llamacpp:{path_text}"),
        display_name: gguf_display_name(&canonical),
        format: LocalModelFormat::Gguf,
        engine: "llamacpp".into(),
        path: path_text,
        source,
        size_bytes: total_size,
        companion_mmproj,
        companion_lora,
        companion_dflash,
        fit_status,
        is_loaded: false,
    })
}

pub fn compute_fit_status(
    engine: FitEngine,
    manifest: Option<&ModelManifest>,
    size_bytes: u64,
    hw: &HardwareProfile,
    ram_gb: f64,
    budget: u64,
) -> FitStatus {
    if let Some(artifact) = manifest {
        let (constrained, constrained_budget) = constrain_to_ram(hw.clone(), ram_gb);
        let request = fit_request(engine, constrained_budget, Vec::new());
        return match FitPlanner::plan(&constrained, artifact, &request) {
            Ok(plan) => {
                if plan.interactive_capable
                    && plan.estimated_memory_bytes.saturating_mul(10)
                        <= constrained_budget.saturating_mul(8)
                {
                    FitStatus::Fits
                } else {
                    FitStatus::Tight
                }
            }
            Err(_) => FitStatus::TooLarge,
        };
    }
    if budget == 0 || size_bytes == 0 {
        return FitStatus::Unknown;
    }
    let estimated = size_bytes.saturating_mul(12) / 10;
    if estimated <= budget.saturating_mul(8) / 10 {
        FitStatus::Fits
    } else if estimated <= budget {
        FitStatus::Tight
    } else {
        FitStatus::TooLarge
    }
}

pub(super) fn scan_root(
    root: &ScanRoot,
    hw: &HardwareProfile,
    ram_gb: f64,
    budget: u64,
    seen_paths: &mut BTreeSet<String>,
    out: &mut Vec<DiscoveredModel>,
) {
    let Some(canonical_root) = root.canonical.as_ref() else {
        return;
    };
    let mut visited_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(canonical_root.clone(), 0)];
    let mut entries_seen: usize = 0;

    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= MAX_DISCOVERED_MODELS || entries_seen >= MAX_ENTRIES_PER_ROOT {
            break;
        }
        let Some(canonical_dir) = canonical_within(&dir, canonical_root) else {
            continue;
        };
        if !visited_dirs.insert(canonical_dir.clone()) {
            continue;
        }

        if !root.gguf_only {
            if let Some(mlx) = inspect_mlx_dir(
                &canonical_dir,
                canonical_root,
                root.source,
                hw,
                ram_gb,
                budget,
            ) {
                if seen_paths.insert(mlx.path.clone()) {
                    out.push(mlx);
                }
                continue;
            }
        }

        let Ok(read_dir) = fs::read_dir(&canonical_dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in read_dir.flatten() {
            entries_seen += 1;
            if entries_seen > MAX_ENTRIES_PER_ROOT {
                break;
            }
            children.push(entry.path());
        }
        children.sort();

        for child in children {
            if out.len() >= MAX_DISCOVERED_MODELS {
                break;
            }
            let Ok(sym_meta) = fs::symlink_metadata(&child) else {
                continue;
            };
            let is_symlink = sym_meta.file_type().is_symlink();
            let Some(canonical_child) = canonical_within(&child, canonical_root) else {
                continue;
            };
            let Ok(meta) = fs::metadata(&canonical_child) else {
                continue;
            };
            if meta.is_dir() {
                if depth < root.max_depth
                    && !(is_symlink && root.source != LocalModelSource::HfCache)
                {
                    stack.push((canonical_child, depth + 1));
                }
            } else if meta.is_file() {
                if let Some(gguf_model) =
                    inspect_gguf_file(&child, canonical_root, root.source, hw, ram_gb, budget)
                {
                    if seen_paths.insert(gguf_model.path.clone()) {
                        out.push(gguf_model);
                    }
                }
            }
        }
    }
}

pub fn ollama_discovered_models(
    tags: Option<&Value>,
    hw: &HardwareProfile,
    ram_gb: f64,
    budget: u64,
) -> Vec<DiscoveredModel> {
    let Some(tags) = tags else {
        return Vec::new();
    };
    let Some(entries) = tags.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for entry in entries {
        let name = entry
            .get("name")
            .or_else(|| entry.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if name.is_empty() || !seen.insert(name.to_string()) {
            continue;
        }
        if ollama::locality(tags, name) != Some(true) {
            continue;
        }
        let size_bytes = entry.get("size").and_then(Value::as_u64).unwrap_or(0);
        let fit_status =
            compute_fit_status(FitEngine::LlamaCpp, None, size_bytes, hw, ram_gb, budget);
        let id = format!("ollama:{name}");
        out.push(DiscoveredModel {
            id: id.clone(),
            display_name: name.to_string(),
            format: LocalModelFormat::Ollama,
            engine: "ollama".into(),
            path: id,
            source: LocalModelSource::Ollama,
            size_bytes,
            companion_mmproj: None,
            companion_lora: None,
            companion_dflash: None,
            fit_status,
            is_loaded: false,
        });
    }
    out
}
