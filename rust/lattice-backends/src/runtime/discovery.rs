#[path = "discovery_scan.rs"]
mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_sys::HardwareProfile;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::fit_launch::constrain_to_ram;
use super::hf;
use super::providers::EnvLookup;

pub use scan::{compute_fit_status, ollama_discovered_models};

pub const MODEL_DIRS_ENV: &str = "LATTICEAI_MODEL_DIRS";
pub const ALLOW_DOWNLOADS_MODELS_ENV: &str = "LATTICEAI_ALLOW_DOWNLOADS_MODELS";
pub const DISCOVERY_SETTINGS_FILE: &str = "local_model_discovery.json";

const MAX_SCAN_DEPTH: usize = 6;
const DOWNLOADS_SCAN_DEPTH: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalModelFormat {
    Gguf,
    Mlx,
    Ollama,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalModelSource {
    Managed,
    HfCache,
    Lmstudio,
    Custom,
    Downloads,
    Ollama,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitStatus {
    Fits,
    Tight,
    TooLarge,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredModel {
    pub id: String,
    pub display_name: String,
    pub format: LocalModelFormat,
    pub engine: String,
    pub path: String,
    pub source: LocalModelSource,
    pub size_bytes: u64,
    pub companion_mmproj: Option<String>,
    pub companion_lora: Option<String>,
    pub companion_dflash: Option<String>,
    pub fit_status: FitStatus,
    pub is_loaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedRoot {
    pub path: String,
    pub source: LocalModelSource,
    pub exists: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverySettings {
    #[serde(default)]
    pub custom_dirs: Vec<String>,
    #[serde(default)]
    pub include_downloads: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DiscoverySettingsPatch {
    #[serde(default)]
    pub add_dir: Option<String>,
    #[serde(default)]
    pub remove_dir: Option<String>,
    #[serde(default)]
    pub custom_dirs: Option<Vec<String>>,
    #[serde(default)]
    pub include_downloads: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverySnapshot {
    pub local_models: Vec<DiscoveredModel>,
    pub custom_dirs: Vec<String>,
    pub include_downloads: bool,
    pub scanned_roots: Vec<ScannedRoot>,
    pub last_scanned_at: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DiscoveryOptions {
    pub include_downloads_override: Option<bool>,
}

#[derive(Debug, Clone)]
pub(super) struct ScanRoot {
    pub path: PathBuf,
    pub canonical: Option<PathBuf>,
    pub source: LocalModelSource,
    pub gguf_only: bool,
    pub max_depth: usize,
}

fn truthy_env(env: EnvLookup<'_>, key: &str) -> bool {
    env(key).is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

pub fn downloads_env_enabled(env: EnvLookup<'_>) -> bool {
    truthy_env(env, ALLOW_DOWNLOADS_MODELS_ENV)
}

fn expand_home(raw: &str, home: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

fn clean_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn validate_custom_dir(raw: &str, home: &Path) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("custom directory path cannot be empty".into());
    }
    let expanded = expand_home(trimmed, home);
    if !expanded.is_absolute() {
        return Err(format!("custom directory must be an absolute path: {raw}"));
    }
    if expanded
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(format!(
            "custom directory cannot contain parent traversal segments: {raw}"
        ));
    }
    let normalized = if expanded.exists() {
        let canonical = fs::canonicalize(&expanded)
            .map_err(|error| format!("cannot resolve directory {raw}: {error}"))?;
        if !canonical.is_dir() {
            return Err(format!("custom path is not a directory: {raw}"));
        }
        canonical
    } else {
        clean_lexical(&expanded)
    };
    if normalized == Path::new("/") || normalized.parent().is_none() {
        return Err("filesystem root cannot be added as a model scan directory".into());
    }
    Ok(normalized.to_string_lossy().into_owned())
}

pub fn deduplicate_dirs(dirs: Vec<String>) -> Vec<String> {
    let mut normalized: Vec<PathBuf> = Vec::new();
    for raw in dirs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = PathBuf::from(trimmed);
        let resolved = fs::canonicalize(&path).unwrap_or_else(|_| clean_lexical(&path));
        if resolved == Path::new("/") || resolved.parent().is_none() {
            continue;
        }
        normalized.push(resolved);
    }
    normalized.sort_by_key(|path| (path.components().count(), path.clone()));
    let mut kept: Vec<PathBuf> = Vec::new();
    for candidate in normalized {
        if kept.iter().any(|parent| candidate.starts_with(parent)) {
            continue;
        }
        kept.push(candidate);
    }
    kept.into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

pub fn env_model_dirs(home: &Path, env: EnvLookup<'_>) -> Vec<String> {
    let Some(raw) = env(MODEL_DIRS_ENV) else {
        return Vec::new();
    };
    let parsed: Vec<String> = std::env::split_paths(&raw)
        .filter_map(|entry| {
            let text = entry.to_string_lossy().into_owned();
            validate_custom_dir(&text, home).ok()
        })
        .collect();
    deduplicate_dirs(parsed)
}

impl DiscoverySettings {
    pub fn settings_path(data_dir: &Path) -> PathBuf {
        data_dir.join(DISCOVERY_SETTINGS_FILE)
    }

    pub fn load(data_dir: &Path, home: &Path) -> Self {
        let path = Self::settings_path(data_dir);
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(mut parsed) = serde_json::from_str::<Self>(&raw) else {
            return Self::default();
        };
        let valid: Vec<String> = parsed
            .custom_dirs
            .into_iter()
            .filter_map(|entry| validate_custom_dir(&entry, home).ok())
            .collect();
        parsed.custom_dirs = deduplicate_dirs(valid);
        parsed
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(data_dir)
            .map_err(|error| format!("create settings dir failed: {error}"))?;
        let target = Self::settings_path(data_dir);
        let temp = data_dir.join(format!("{DISCOVERY_SETTINGS_FILE}.tmp"));
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("serialize discovery settings failed: {error}"))?;
        fs::write(&temp, bytes)
            .map_err(|error| format!("write temp discovery settings failed: {error}"))?;
        fs::rename(&temp, &target)
            .map_err(|error| format!("replace discovery settings failed: {error}"))?;
        Ok(())
    }

    pub fn apply_patch(
        &mut self,
        patch: DiscoverySettingsPatch,
        home: &Path,
    ) -> Result<(), String> {
        if let Some(replace) = patch.custom_dirs {
            let mut validated = Vec::with_capacity(replace.len());
            for entry in replace {
                validated.push(validate_custom_dir(&entry, home)?);
            }
            self.custom_dirs = deduplicate_dirs(validated);
        }
        if let Some(add) = patch.add_dir {
            let valid = validate_custom_dir(&add, home)?;
            self.custom_dirs.push(valid);
            self.custom_dirs = deduplicate_dirs(std::mem::take(&mut self.custom_dirs));
        }
        if let Some(remove) = patch.remove_dir {
            let trimmed = remove.trim();
            if !trimmed.is_empty() {
                let target_expanded = expand_home(trimmed, home);
                let target_canonical = fs::canonicalize(&target_expanded)
                    .unwrap_or_else(|_| clean_lexical(&target_expanded));
                self.custom_dirs.retain(|existing| {
                    let existing_path = PathBuf::from(existing);
                    let existing_canonical = fs::canonicalize(&existing_path)
                        .unwrap_or_else(|_| clean_lexical(&existing_path));
                    existing != trimmed && existing_canonical != target_canonical
                });
            }
        }
        if let Some(include_downloads) = patch.include_downloads {
            self.include_downloads = include_downloads;
        }
        Ok(())
    }
}

fn hf_cache_root(home: &Path, env: EnvLookup<'_>) -> PathBuf {
    if let Some(hub_cache) = env("HF_HUB_CACHE").filter(|v| !v.trim().is_empty()) {
        return expand_home(&hub_cache, home);
    }
    if let Some(hf_home) = env("HF_HOME").filter(|v| !v.trim().is_empty()) {
        return expand_home(&hf_home, home).join("hub");
    }
    hf::hf_hub_root(home)
}

fn resolve_scan_roots(
    home: &Path,
    settings: &DiscoverySettings,
    env: EnvLookup<'_>,
    include_downloads: bool,
) -> Vec<ScanRoot> {
    let mut raw: Vec<ScanRoot> = Vec::new();
    let push_root = |out: &mut Vec<ScanRoot>,
                     path: PathBuf,
                     source: LocalModelSource,
                     gguf_only: bool,
                     max_depth: usize| {
        let canonical = path
            .is_dir()
            .then(|| fs::canonicalize(&path).ok())
            .flatten();
        out.push(ScanRoot {
            path,
            canonical,
            source,
            gguf_only,
            max_depth,
        });
    };

    push_root(
        &mut raw,
        hf::hf_models_root(home),
        LocalModelSource::Managed,
        false,
        MAX_SCAN_DEPTH,
    );
    push_root(
        &mut raw,
        hf_cache_root(home, env),
        LocalModelSource::HfCache,
        false,
        MAX_SCAN_DEPTH,
    );
    for lmstudio in [
        home.join(".lmstudio").join("models"),
        home.join(".cache").join("lm-studio").join("models"),
    ] {
        if lmstudio.is_dir() {
            push_root(
                &mut raw,
                lmstudio,
                LocalModelSource::Lmstudio,
                false,
                MAX_SCAN_DEPTH,
            );
        }
    }

    let mut custom_combined = settings.custom_dirs.clone();
    custom_combined.extend(env_model_dirs(home, env));
    for dir in deduplicate_dirs(custom_combined) {
        push_root(
            &mut raw,
            PathBuf::from(dir),
            LocalModelSource::Custom,
            false,
            MAX_SCAN_DEPTH,
        );
    }

    if include_downloads {
        push_root(
            &mut raw,
            home.join("Downloads"),
            LocalModelSource::Downloads,
            true,
            DOWNLOADS_SCAN_DEPTH,
        );
    }

    let mut deduped: Vec<ScanRoot> = Vec::new();
    let mut seen_canonical: Vec<PathBuf> = Vec::new();
    let mut seen_lexical: BTreeSet<PathBuf> = BTreeSet::new();
    for root in raw {
        if let Some(ref canonical) = root.canonical {
            if seen_canonical
                .iter()
                .any(|existing| canonical.starts_with(existing))
            {
                continue;
            }
            seen_canonical.push(canonical.clone());
            deduped.push(root);
        } else {
            let cleaned = clean_lexical(&root.path);
            if seen_lexical.insert(cleaned) {
                deduped.push(root);
            }
        }
    }
    deduped
}

pub fn effective_roots_summary(
    home: &Path,
    settings: &DiscoverySettings,
    env: EnvLookup<'_>,
    include_downloads: bool,
) -> Vec<ScannedRoot> {
    resolve_scan_roots(home, settings, env, include_downloads)
        .into_iter()
        .map(|root| ScannedRoot {
            exists: root.canonical.is_some(),
            path: root
                .canonical
                .unwrap_or(root.path)
                .to_string_lossy()
                .into_owned(),
            source: root.source,
        })
        .collect()
}

pub fn allowed_external_roots(
    home: &Path,
    data_dir: &Path,
    settings: &DiscoverySettings,
    env: EnvLookup<'_>,
    include_downloads_override: Option<bool>,
) -> Vec<PathBuf> {
    let include_downloads = include_downloads_override
        .unwrap_or(settings.include_downloads || downloads_env_enabled(env));
    let mut candidates: Vec<PathBuf> = vec![
        data_dir.to_path_buf(),
        home.join(".ltcai"),
        home.join(".cache").join("huggingface"),
        home.join(".lmstudio").join("models"),
        home.join(".cache").join("lm-studio").join("models"),
    ];
    for key in ["HF_HOME", "HF_HUB_CACHE", "LATTICEAI_DATA_DIR"] {
        if let Some(val) = env(key).filter(|v| !v.trim().is_empty()) {
            candidates.push(expand_home(&val, home));
        }
    }
    for dir in &settings.custom_dirs {
        candidates.push(PathBuf::from(dir));
    }
    for dir in env_model_dirs(home, env) {
        candidates.push(PathBuf::from(dir));
    }
    if include_downloads {
        candidates.push(home.join("Downloads"));
    }
    let mut canonicals = Vec::new();
    for candidate in candidates {
        if let Ok(resolved) = fs::canonicalize(&candidate) {
            if resolved != Path::new("/")
                && resolved.parent().is_some()
                && !canonicals.contains(&resolved)
            {
                canonicals.push(resolved);
            }
        }
    }
    canonicals
}

pub fn validate_allowed_model_path(
    raw: &str,
    home: &Path,
    data_dir: &Path,
    settings: &DiscoverySettings,
    env: EnvLookup<'_>,
    include_downloads_override: Option<bool>,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("model path is empty".into());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("model path must be an absolute path on this machine".into());
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("model path cannot contain parent traversal segments".into());
    }
    let canonical =
        fs::canonicalize(&path).map_err(|error| format!("model path not accessible: {error}"))?;
    if canonical == Path::new("/") || canonical.parent().is_none() {
        return Err("filesystem root is not a valid model path".into());
    }
    let roots = allowed_external_roots(home, data_dir, settings, env, include_downloads_override);
    if roots.iter().any(|root| canonical.starts_with(root)) {
        return Ok(canonical);
    }
    Err(format!(
        "model path is outside allowed model directories; add its parent folder in settings or {MODEL_DIRS_ENV}"
    ))
}

pub fn scan_local_models(
    home: &Path,
    data_dir: &Path,
    env: EnvLookup<'_>,
    hw: &HardwareProfile,
    ram_gb: f64,
    ollama_tags: Option<&Value>,
    options: DiscoveryOptions,
) -> DiscoverySnapshot {
    let settings = DiscoverySettings::load(data_dir, home);
    let include_downloads = options
        .include_downloads_override
        .unwrap_or(settings.include_downloads || downloads_env_enabled(env));
    let roots = resolve_scan_roots(home, &settings, env, include_downloads);
    let (constrained_hw, budget) = constrain_to_ram(hw.clone(), ram_gb);

    let mut seen_paths: BTreeSet<String> = BTreeSet::new();
    let mut models: Vec<DiscoveredModel> = Vec::new();
    for root in &roots {
        scan::scan_root(
            root,
            &constrained_hw,
            ram_gb,
            budget,
            &mut seen_paths,
            &mut models,
        );
    }
    models.extend(ollama_discovered_models(
        ollama_tags,
        &constrained_hw,
        ram_gb,
        budget,
    ));

    let scanned_roots = roots
        .into_iter()
        .map(|root| ScannedRoot {
            exists: root.canonical.is_some(),
            path: root
                .canonical
                .unwrap_or(root.path)
                .to_string_lossy()
                .into_owned(),
            source: root.source,
        })
        .collect();

    let last_scanned_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    DiscoverySnapshot {
        local_models: models,
        custom_dirs: settings.custom_dirs,
        include_downloads: settings.include_downloads,
        scanned_roots,
        last_scanned_at,
    }
}

pub fn mark_loaded_models(
    models: &mut [DiscoveredModel],
    loaded_ids: &[String],
    current: Option<&str>,
) {
    let mut active_keys: BTreeSet<String> = BTreeSet::new();
    let mut push_key = |raw: &str| {
        let plain = raw.split_once("::").map_or(raw, |(left, _)| left);
        active_keys.insert(plain.to_string());
        if let Some(stripped) = plain
            .strip_prefix("local_mlx:")
            .or_else(|| plain.strip_prefix("mlx:"))
            .or_else(|| plain.strip_prefix("llamacpp:"))
            .or_else(|| plain.strip_prefix("ollama:"))
        {
            active_keys.insert(stripped.to_string());
        }
    };
    for id in loaded_ids {
        push_key(id);
    }
    if let Some(curr) = current {
        push_key(curr);
    }
    let mut canonical_active: BTreeMap<String, bool> = BTreeMap::new();
    for key in &active_keys {
        if Path::new(key).is_absolute() {
            if let Ok(resolved) = fs::canonicalize(key) {
                canonical_active.insert(resolved.to_string_lossy().into_owned(), true);
            }
        }
    }
    for model in models {
        let stripped_id = model
            .id
            .split_once(':')
            .map_or(model.id.as_str(), |(_, rest)| rest);
        model.is_loaded = active_keys.contains(&model.id)
            || active_keys.contains(&model.path)
            || active_keys.contains(stripped_id)
            || canonical_active.contains_key(&model.path);
    }
}

#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
