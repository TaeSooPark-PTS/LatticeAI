use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::catalog;
use super::providers::EnvLookup;
use crate::assets::sha256_file;

pub const HF_REVISIONS_ENV: &str = "LATTICEAI_HF_REVISIONS";
pub const HF_ALLOW_UNPINNED_ENV: &str = "LATTICEAI_HF_ALLOW_UNPINNED";
pub const HF_REQUIRE_PINNED_ENV: &str = "LATTICEAI_HF_REQUIRE_PINNED";
pub const HF_SHA256_ENV: &str = "LATTICEAI_HF_SHA256";
pub const HF_REQUIRE_SHA256_ENV: &str = "LATTICEAI_HF_REQUIRE_SHA256";
pub const MANAGED_REVISION_FILE: &str = ".lattice-hf-revision";
pub const DEFAULT_HF_ENDPOINT: &str = "https://huggingface.co";
pub const GGUF_QUANT_PREFERENCE: [&str; 8] = [
    "q4_k_m", "q4_0", "iq4_xs", "mxfp4", "q4_k_s", "q3_k_m", "q2_k", "q8_0",
];
const AUXILIARY_GGUF_PREFIXES: [&str; 4] = ["mmproj-", "mtp-", "dflash-", "eagle3-"];
const WEIGHT_SUFFIXES: [&str; 4] = [".safetensors", ".bin", ".gguf", ".onnx"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionSource {
    Pinned,
    Override,
    Unpinned,
}

impl RevisionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            RevisionSource::Pinned => "pinned",
            RevisionSource::Override => "override",
            RevisionSource::Unpinned => "unpinned",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionRequest {
    pub repo_id: String,
    pub revision: Option<String>,
    pub source: RevisionSource,
}

fn truthy(env: EnvLookup<'_>, key: &str) -> bool {
    env(key).is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

pub fn is_commit_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.trim().len() == 64 && value.trim().bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn allow_unpinned(env: EnvLookup<'_>) -> bool {
    !truthy(env, HF_REQUIRE_PINNED_ENV) && truthy(env, HF_ALLOW_UNPINNED_ENV)
}

pub fn pinned_revision(repo_id: &str) -> Option<String> {
    let key = repo_id.trim().to_ascii_lowercase();
    catalog::data()
        .get("hf_pinned_revisions")
        .and_then(Value::as_object)?
        .iter()
        .find(|(repo, _)| repo.to_ascii_lowercase() == key)
        .and_then(|(_, sha)| sha.as_str().map(str::to_string))
}

pub fn revision_overrides(env: EnvLookup<'_>) -> Result<BTreeMap<String, String>, String> {
    let mut overrides = BTreeMap::new();
    for item in env(HF_REVISIONS_ENV).unwrap_or_default().split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        match item.split_once('=') {
            Some((repo, revision)) if !repo.trim().is_empty() && !revision.trim().is_empty() => {
                overrides.insert(
                    repo.trim().to_ascii_lowercase(),
                    revision.trim().to_string(),
                );
            }
            _ => {
                return Err(format!(
                    "{HF_REVISIONS_ENV} entry {item:?} must look like org/repo=<revision>"
                ))
            }
        }
    }
    Ok(overrides)
}

pub fn resolve_revision(repo_id: &str, env: EnvLookup<'_>) -> RevisionRequest {
    let repo = repo_id.trim().to_string();
    if let Some(configured) = revision_overrides(env)
        .unwrap_or_default()
        .get(&repo.to_ascii_lowercase())
    {
        return RevisionRequest {
            repo_id: repo,
            revision: Some(configured.clone()),
            source: RevisionSource::Override,
        };
    }
    match pinned_revision(&repo) {
        Some(pinned) => RevisionRequest {
            repo_id: repo,
            revision: Some(pinned),
            source: RevisionSource::Pinned,
        },
        None => RevisionRequest {
            repo_id: repo,
            revision: None,
            source: RevisionSource::Unpinned,
        },
    }
}

pub fn require_pinned(request: &RevisionRequest, env: EnvLookup<'_>) -> Result<(), String> {
    let pinned = request.revision.as_deref().is_some_and(is_commit_sha);
    if pinned || allow_unpinned(env) {
        return Ok(());
    }
    Err(format!(
        "Unpinned Hugging Face repo {:?} refused; set {HF_REVISIONS_ENV}='{}=<40-char-sha>' or opt in with {HF_ALLOW_UNPINNED_ENV}=1 (when {HF_REQUIRE_PINNED_ENV} is off)",
        request.repo_id, request.repo_id
    ))
}

pub fn sha256_overrides(env: EnvLookup<'_>) -> Result<BTreeMap<String, String>, String> {
    let mut overrides = BTreeMap::new();
    for item in env(HF_SHA256_ENV).unwrap_or_default().split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let parsed = item
            .split_once('=')
            .map(|(target, digest)| {
                (
                    target.trim().to_ascii_lowercase(),
                    digest.trim().to_ascii_lowercase(),
                )
            })
            .filter(|(target, digest)| !target.is_empty() && is_sha256_hex(digest));
        match parsed {
            Some((target, digest)) => {
                overrides.insert(target, digest);
            }
            None => {
                return Err(format!(
                    "{HF_SHA256_ENV} entry {item:?} must look like org/repo/file=<64-hex-sha256>"
                ))
            }
        }
    }
    Ok(overrides)
}

fn pinned_sha256(scoped: &str) -> Option<String> {
    catalog::data()
        .get("hf_pinned_sha256")
        .and_then(Value::as_object)?
        .iter()
        .find(|(key, _)| key.to_ascii_lowercase() == scoped)
        .and_then(|(_, digest)| digest.as_str().map(str::to_ascii_lowercase))
}

pub fn expected_sha256(repo_id: &str, filename: &str, env: EnvLookup<'_>) -> Option<String> {
    let repo_key = repo_id.trim().to_ascii_lowercase();
    let file_key = filename.trim().trim_start_matches('/').to_ascii_lowercase();
    let overrides = sha256_overrides(env).unwrap_or_default();
    if !repo_key.is_empty() && !file_key.is_empty() {
        let scoped = format!("{repo_key}/{file_key}");
        if let Some(digest) = overrides
            .get(&scoped)
            .cloned()
            .or_else(|| pinned_sha256(&scoped))
        {
            return Some(digest);
        }
    }
    overrides.get(&file_key).cloned()
}

fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

pub fn verify_snapshot_integrity(
    snapshot: &Path,
    repo_id: &str,
    env: EnvLookup<'_>,
) -> Result<BTreeMap<String, String>, String> {
    let mut verified = BTreeMap::new();
    if !snapshot.is_dir() {
        return Ok(verified);
    }
    let overrides = sha256_overrides(env)?;
    let prefix = format!("{}/", repo_id.trim().to_ascii_lowercase());
    let pinned_keys: Vec<String> = catalog::data()
        .get("hf_pinned_sha256")
        .and_then(Value::as_object)
        .map(|map| map.keys().map(|key| key.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    let configured = overrides
        .keys()
        .chain(pinned_keys.iter())
        .any(|key| key.starts_with(&prefix) || !key.contains('/'));
    let strict = truthy(env, HF_REQUIRE_SHA256_ENV);
    if !configured && !strict {
        return Ok(verified);
    }
    for path in walk_files(snapshot) {
        let Ok(relative) = path.strip_prefix(snapshot) else {
            continue;
        };
        let rel = relative.to_string_lossy().replace('\\', "/");
        let expected = expected_sha256(repo_id, &rel, env);
        let is_weight = WEIGHT_SUFFIXES.iter().any(|suffix| rel.ends_with(suffix));
        if expected.is_none() && !(strict && is_weight) {
            continue;
        }
        if expected.is_none() {
            return Err(format!(
                "SHA-256 verification required for {rel}, but no expected digest was configured"
            ));
        }
        let actual = sha256_file(&path).map_err(|error| format!("{rel}: {error}"))?;
        if let Some(expected) = expected {
            if actual != expected {
                return Err(format!(
                    "SHA-256 mismatch for {rel}: expected {expected}, got {actual}"
                ));
            }
        }
        verified.insert(rel, actual);
    }
    Ok(verified)
}

pub fn hf_models_root(home: &Path) -> PathBuf {
    home.join(".ltcai").join("hf-models")
}

pub fn hf_hub_root(home: &Path) -> PathBuf {
    home.join(".cache").join("huggingface").join("hub")
}

pub fn hf_model_dir(home: &Path, repo_id: &str, env: EnvLookup<'_>) -> PathBuf {
    let root = hf_models_root(home).join(repo_id.replace('/', "__"));
    match resolve_revision(repo_id, env).revision {
        Some(revision) if is_commit_sha(&revision) => root.join("revisions").join(revision),
        _ => root,
    }
}

fn is_secondary_gguf_shard(base: &str) -> bool {
    let Some(stem) = base.strip_suffix(".gguf") else {
        return false;
    };
    let Some((prefix, _total)) = stem.rsplit_once("-of-") else {
        return false;
    };
    let Some((_, index)) = prefix.rsplit_once('-') else {
        return false;
    };
    index.len() == 5 && index.bytes().all(|byte| byte.is_ascii_digit()) && index != "00001"
}

pub fn is_lora_gguf(filename: &str) -> bool {
    let base = Path::new(filename)
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    base.ends_with(".gguf") && (base.contains("lora") || base.contains("multilingual-fix"))
}

fn read_u32_le(buf: &[u8], cursor: &mut usize) -> Option<u32> {
    let end = cursor.checked_add(4)?;
    let bytes: [u8; 4] = buf.get(*cursor..end)?.try_into().ok()?;
    *cursor = end;
    Some(u32::from_le_bytes(bytes))
}

fn read_u64_le(buf: &[u8], cursor: &mut usize) -> Option<u64> {
    let end = cursor.checked_add(8)?;
    let bytes: [u8; 8] = buf.get(*cursor..end)?.try_into().ok()?;
    *cursor = end;
    Some(u64::from_le_bytes(bytes))
}

fn read_gguf_str<'a>(buf: &'a [u8], cursor: &mut usize) -> Option<&'a str> {
    let len = usize::try_from(read_u64_le(buf, cursor)?).ok()?;
    let end = cursor.checked_add(len)?;
    let text = std::str::from_utf8(buf.get(*cursor..end)?).ok()?;
    *cursor = end;
    Some(text)
}

fn gguf_scalar_len(vtype: u32) -> Option<usize> {
    match vtype {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

pub fn gguf_header_is_lora(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; 16_384];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    let buf = &buf[..n];
    if buf.len() < 24 || &buf[..4] != b"GGUF" {
        return false;
    }
    let mut cursor = 4usize;
    let Some(version) = read_u32_le(buf, &mut cursor) else {
        return false;
    };
    if !(2..=3).contains(&version) {
        return false;
    }
    if read_u64_le(buf, &mut cursor).is_none() {
        return false;
    }
    let Some(kv_count) = read_u64_le(buf, &mut cursor) else {
        return false;
    };
    for _ in 0..kv_count.min(32) {
        let Some(key) = read_gguf_str(buf, &mut cursor) else {
            break;
        };
        let Some(vtype) = read_u32_le(buf, &mut cursor) else {
            break;
        };
        if vtype == 8 {
            let Some(value) = read_gguf_str(buf, &mut cursor) else {
                break;
            };
            if (key == "general.type" && value.eq_ignore_ascii_case("adapter"))
                || (key == "adapter.type" && value.eq_ignore_ascii_case("lora"))
            {
                return true;
            }
        } else if let Some(size) = gguf_scalar_len(vtype) {
            let Some(next) = cursor.checked_add(size) else {
                break;
            };
            if next > buf.len() {
                break;
            }
            cursor = next;
        } else {
            break;
        }
    }
    false
}

pub fn is_lora_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "gguf")
        && (is_lora_gguf(&path.to_string_lossy()) || gguf_header_is_lora(path))
}

pub fn is_auxiliary_gguf(filename: &str) -> bool {
    let base = Path::new(filename)
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    AUXILIARY_GGUF_PREFIXES
        .iter()
        .any(|prefix| base.starts_with(prefix))
        || base.contains("imatrix")
        || is_lora_gguf(&base)
        || is_secondary_gguf_shard(&base)
}

fn has_extension(dir: &Path, suffix: &str) -> bool {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().ends_with(suffix))
        })
        .unwrap_or(false)
}

fn has_tokenizer(dir: &Path) -> bool {
    ["tokenizer.json", "tokenizer.model", "tokenizer_config.json"]
        .iter()
        .any(|name| dir.join(name).exists())
}

pub fn looks_like_model_dir(dir: &Path) -> bool {
    dir.is_dir()
        && dir.join("config.json").exists()
        && (has_extension(dir, ".safetensors") || has_extension(dir, ".bin"))
        && has_tokenizer(dir)
}

pub fn shards_complete(dir: &Path) -> bool {
    let index = dir.join("model.safetensors.index.json");
    let Ok(text) = std::fs::read_to_string(&index) else {
        return !index.exists();
    };
    let Ok(payload) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    let Some(map) = payload.get("weight_map").and_then(Value::as_object) else {
        return true;
    };
    map.values()
        .filter_map(Value::as_str)
        .filter(|shard| !shard.is_empty())
        .all(|shard| dir.join(shard).exists())
}

pub fn managed_revision_matches(dir: &Path, request: &RevisionRequest) -> bool {
    let Some(revision) = &request.revision else {
        return true;
    };
    std::fs::read_to_string(dir.join(MANAGED_REVISION_FILE))
        .map(|stored| is_commit_sha(revision) && stored.trim() == revision)
        .unwrap_or(false)
}

fn read_ref(repo_dir: &Path, reference: &str) -> Option<String> {
    let value = std::fs::read_to_string(repo_dir.join("refs").join(reference)).ok()?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub fn cached_snapshot(
    home: &Path,
    request: &RevisionRequest,
    env: EnvLookup<'_>,
) -> Option<PathBuf> {
    let repo_dir =
        hf_hub_root(home).join(format!("models--{}", request.repo_id.replace('/', "--")));
    let commit = match request.revision.as_deref() {
        Some(revision) if is_commit_sha(revision) => Some(revision.to_string()),
        Some(revision) => read_ref(&repo_dir, revision),
        None => read_ref(&repo_dir, "main"),
    };
    let exact = commit
        .map(|commit| repo_dir.join("snapshots").join(commit))
        .filter(|candidate| looks_like_model_dir(candidate));
    let found = match exact {
        Some(found) => found,
        None if request.revision.is_some() => return None,
        None => newest_complete_snapshot(&repo_dir)?,
    };
    verify_snapshot_integrity(&found, &request.repo_id, env).ok()?;
    Some(found)
}

fn newest_complete_snapshot(repo_dir: &Path) -> Option<PathBuf> {
    let mut snapshots: Vec<(std::time::SystemTime, PathBuf)> =
        std::fs::read_dir(repo_dir.join("snapshots"))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .map(|path| {
                let modified = path
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                (modified, path)
            })
            .collect();
    snapshots.sort_by(|a, b| b.cmp(a));
    snapshots
        .into_iter()
        .map(|(_, path)| path)
        .find(|path| looks_like_model_dir(path))
}

pub fn normalize_omlx_repo(repo_id: &str) -> String {
    if !repo_id.contains('/') && repo_id.contains("--") {
        repo_id.replacen("--", "/", 1)
    } else {
        repo_id.to_string()
    }
}

pub fn resolve_local_model(
    home: &Path,
    repo_id: &str,
    provider: &str,
    env: EnvLookup<'_>,
) -> Option<PathBuf> {
    let explicit = PathBuf::from(repo_id);
    if explicit.is_absolute() && explicit.exists() {
        return Some(explicit);
    }
    let repo = if provider == "omlx" {
        normalize_omlx_repo(repo_id)
    } else {
        repo_id.to_string()
    };
    let request = resolve_revision(&repo, env);
    let managed = hf_model_dir(home, &repo, env);
    let managed_ready = managed.is_dir() && managed_revision_matches(&managed, &request);
    if !managed_ready {
        if matches!(provider, "local_mlx" | "omlx" | "vllm") {
            return cached_snapshot(home, &request, env);
        }
        return None;
    }
    verify_snapshot_integrity(&managed, &repo, env).ok()?;
    let ready = if provider == "llamacpp" {
        walk_files(&managed).iter().any(|path| {
            path.extension().is_some_and(|ext| ext == "gguf")
                && !is_auxiliary_gguf(&path.to_string_lossy())
                && !is_lora_path(path)
        })
    } else {
        looks_like_model_dir(&managed) && shards_complete(&managed)
    };
    ready.then_some(managed)
}

pub fn model_ready(home: &Path, repo_id: &str, provider: &str, env: EnvLookup<'_>) -> bool {
    resolve_local_model(home, repo_id, provider, env).is_some()
}

pub fn companion_lora(dir: &Path) -> Option<PathBuf> {
    walk_files(dir).into_iter().find(|path| is_lora_path(path))
}

pub fn preferred_gguf(dir: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    preferred_gguf_for_budget(dir, 0)
}

pub fn preferred_gguf_for_budget(
    dir: &Path,
    budget_bytes: u64,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let ggufs: Vec<PathBuf> = walk_files(dir)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "gguf"))
        .collect();
    let name = |path: &PathBuf| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let primary: Vec<&PathBuf> = ggufs
        .iter()
        .filter(|path| !is_auxiliary_gguf(&name(path)) && !is_lora_path(path))
        .collect();
    if primary.is_empty() {
        return None;
    }
    let candidates: Vec<super::fit_planner::GgufCandidate> = primary
        .iter()
        .map(|path| super::fit_planner::GgufCandidate {
            filename: name(path),
            size_bytes: std::fs::metadata(path)
                .ok()
                .map(|meta| meta.len())
                .filter(|&len| len > 0),
        })
        .collect();
    let chosen_name = super::fit_planner::select_gguf_for_budget(&candidates, budget_bytes)
        .map(|candidate| candidate.filename.as_str());
    let chosen = chosen_name
        .and_then(|target| primary.iter().find(|path| name(path) == target))
        .or_else(|| primary.first())
        .map(|path| (*path).clone())?;
    let mmproj = ggufs
        .iter()
        .find(|path| name(path).starts_with("mmproj-"))
        .cloned();
    Some((chosen, mmproj))
}

pub fn public_mirrors(repo_id: &str) -> Vec<String> {
    catalog::data()
        .get("public_gguf_mirrors")
        .and_then(|mirrors| mirrors.get(repo_id.trim().to_ascii_lowercase()))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn hf_token(env: EnvLookup<'_>) -> Option<String> {
    ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN", "HUGGINGFACE_TOKEN"]
        .iter()
        .find_map(|key| {
            env(key)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

pub fn hf_endpoint(env: EnvLookup<'_>) -> String {
    [
        "HF_ENDPOINT",
        "HUGGINGFACE_HUB_ENDPOINT",
        "LATTICEAI_HF_MIRROR",
    ]
    .iter()
    .find_map(|key| {
        env(key)
            .map(|value| value.trim().trim_end_matches('/').to_string())
            .filter(|value| !value.is_empty())
    })
    .unwrap_or_else(|| DEFAULT_HF_ENDPOINT.to_string())
}

pub fn download_candidates(repo_id: &str, env: EnvLookup<'_>) -> (Vec<String>, bool) {
    let mirrors = public_mirrors(repo_id);
    if !mirrors.is_empty() && hf_token(env).is_none() {
        let mut candidates = mirrors;
        candidates.push(repo_id.to_string());
        (candidates, true)
    } else {
        let mut candidates = vec![repo_id.to_string()];
        candidates.extend(mirrors.into_iter().filter(|mirror| mirror != repo_id));
        (candidates, false)
    }
}

pub fn is_gated_error(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    [
        "gated",
        "401",
        "403",
        "unauthorized",
        "forbidden",
        "access to model",
        "cannot access gated repo",
        "restricted",
        "authentication",
        "token is required",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn pinned_repos_resolve_to_their_commit() {
        let env = env_of(&[]);
        let request = resolve_revision("mlx-community/gemma-4-e4b-it-4bit", &env);
        assert_eq!(request.source, RevisionSource::Pinned);
        assert_eq!(
            request.revision.as_deref(),
            Some("475b9088d29754a3379866cf5aeb6b41acd313c2")
        );
        assert!(require_pinned(&request, &env).is_ok());
        let unknown = resolve_revision("someone/unknown", &env);
        assert_eq!(unknown.source, RevisionSource::Unpinned);
        assert!(require_pinned(&unknown, &env).is_err());
        let allow = env_of(&[(HF_ALLOW_UNPINNED_ENV, "1")]);
        assert!(require_pinned(&unknown, &allow).is_ok());
        let strict = env_of(&[
            (HF_ALLOW_UNPINNED_ENV, "1"),
            (HF_REQUIRE_PINNED_ENV, "true"),
        ]);
        assert!(require_pinned(&unknown, &strict).is_err());
    }

    #[test]
    fn overrides_beat_pins_and_malformed_entries_are_rejected() {
        let env = env_of(&[(HF_REVISIONS_ENV, "Someone/Unknown=main")]);
        let request = resolve_revision("someone/unknown", &env);
        assert_eq!(request.source, RevisionSource::Override);
        assert_eq!(request.revision.as_deref(), Some("main"));
        assert!(revision_overrides(&env_of(&[(HF_REVISIONS_ENV, "broken")])).is_err());
        assert!(sha256_overrides(&env_of(&[(HF_SHA256_ENV, "a/b/c=xyz")])).is_err());
    }

    #[test]
    fn managed_dirs_are_revision_scoped_and_checked() {
        let home = tempfile::tempdir().expect("home");
        let env = env_of(&[]);
        let repo = "mlx-community/gemma-4-e4b-it-4bit";
        let dir = hf_model_dir(home.path(), repo, &env);
        assert!(dir.ends_with("revisions/475b9088d29754a3379866cf5aeb6b41acd313c2"));
        assert!(!model_ready(home.path(), repo, "local_mlx", &env));
        std::fs::create_dir_all(&dir).expect("dir");
        for name in ["config.json", "model.safetensors", "tokenizer.json"] {
            std::fs::write(dir.join(name), b"{}").expect("file");
        }
        assert!(!model_ready(home.path(), repo, "local_mlx", &env));
        std::fs::write(
            dir.join(MANAGED_REVISION_FILE),
            "475b9088d29754a3379866cf5aeb6b41acd313c2",
        )
        .expect("marker");
        assert!(model_ready(home.path(), repo, "local_mlx", &env));
        std::fs::write(
            dir.join("model.safetensors.index.json"),
            r#"{"weight_map":{"a":"model-00002.safetensors"}}"#,
        )
        .expect("index");
        assert!(!model_ready(home.path(), repo, "local_mlx", &env));
    }

    #[test]
    fn a_sha256_mismatch_fails_integrity() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("model.gguf"), b"weights").expect("file");
        let wrong = env_of(&[(
            HF_SHA256_ENV,
            "org/repo/model.gguf=0000000000000000000000000000000000000000000000000000000000000000",
        )]);
        let error =
            verify_snapshot_integrity(dir.path(), "org/repo", &wrong).expect_err("mismatch");
        assert!(error.contains("SHA-256 mismatch"));
        let strict = env_of(&[(HF_REQUIRE_SHA256_ENV, "1")]);
        assert!(verify_snapshot_integrity(dir.path(), "org/repo", &strict).is_err());
        assert!(verify_snapshot_integrity(dir.path(), "org/repo", &env_of(&[])).is_ok());
    }

    #[test]
    fn gguf_selection_prefers_the_documented_quant_order() {
        let dir = tempfile::tempdir().expect("dir");
        for name in [
            "model-Q8_0.gguf",
            "model-Q4_K_M.gguf",
            "mmproj-model-f16.gguf",
            "imatrix.gguf",
        ] {
            std::fs::write(dir.path().join(name), b"x").expect("file");
        }
        let (model, mmproj) = preferred_gguf(dir.path()).expect("gguf");
        assert!(model.ends_with("model-Q4_K_M.gguf"));
        assert!(mmproj.is_some_and(|path| path.ends_with("mmproj-model-f16.gguf")));
        assert!(is_auxiliary_gguf("mtp-model.gguf"));
        assert!(is_auxiliary_gguf(
            "Qwen4-35B-A3B-UD-IQ4_XS-00002-of-00002.gguf"
        ));
        assert!(!is_auxiliary_gguf(
            "Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"
        ));
    }

    fn write_minimal_lora_gguf(path: &Path) {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"GGUF");
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&2u64.to_le_bytes());
        for (key, value) in [("general.type", "adapter"), ("adapter.type", "lora")] {
            bytes.extend_from_slice(&(key.len() as u64).to_le_bytes());
            bytes.extend_from_slice(key.as_bytes());
            bytes.extend_from_slice(&8u32.to_le_bytes());
            bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
            bytes.extend_from_slice(value.as_bytes());
        }
        std::fs::write(path, bytes).expect("lora gguf");
    }

    #[test]
    fn companion_lora_detects_adapter_headers_and_excludes_from_primary_gguf() {
        let dir = tempfile::tempdir().expect("dir");
        let sub = dir.path().join("UD-IQ4_XS");
        std::fs::create_dir_all(&sub).expect("sub");
        std::fs::write(
            sub.join("Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"),
            b"weights",
        )
        .expect("shard1");
        std::fs::write(
            sub.join("Qwen4-35B-A3B-UD-IQ4_XS-00002-of-00002.gguf"),
            b"weights2",
        )
        .expect("shard2");
        std::fs::write(dir.path().join("mmproj-BF16.gguf"), b"vision").expect("mmproj");
        let adapter = dir.path().join("custom-script-fix.gguf");
        write_minimal_lora_gguf(&adapter);
        assert!(gguf_header_is_lora(&adapter));
        assert!(is_lora_gguf("qwen4-35b-a3b-multilingual-fix.gguf"));
        assert_eq!(companion_lora(dir.path()), Some(adapter));
        let (primary, mmproj) = preferred_gguf(dir.path()).expect("primary");
        assert!(primary.ends_with("Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"));
        assert!(mmproj.is_some_and(|p| p.ends_with("mmproj-BF16.gguf")));
    }

    #[test]
    fn mirrors_lead_only_without_a_token() {
        let none = env_of(&[]);
        let (candidates, proactive) = download_candidates("ggml-org/Qwen3.8-27B-GGUF", &none);
        assert!(proactive);
        assert_eq!(candidates[0], "unsloth/Qwen3.8-27B-GGUF");
        let token = env_of(&[("HF_TOKEN", "t")]);
        let (candidates, proactive) = download_candidates("ggml-org/Qwen3.8-27B-GGUF", &token);
        assert!(!proactive);
        assert_eq!(candidates[0], "ggml-org/Qwen3.8-27B-GGUF");
        assert_eq!(
            hf_endpoint(&env_of(&[("HF_ENDPOINT", "https://m.example/")])),
            "https://m.example"
        );
        assert!(is_gated_error("403 Forbidden"));
    }
}
