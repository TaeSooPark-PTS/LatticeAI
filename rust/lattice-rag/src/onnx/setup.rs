use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use super::manifest::{
    load_verified, mismatch, sha256_file, storage_error, valid_sha256, ImagePreprocess,
    ManifestFile, ModelKind, ModelManifest, Pooling, MANIFEST_FILE,
};
use super::media_config::{CaptionConfig, GenerationConfig};

pub const PART_SUFFIX: &str = ".part";
pub const DISK_MARGIN_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupPhase {
    Queued,
    Preflight,
    Downloading,
    Verifying,
    Installing,
    Done,
    Failed,
    Cancelled,
}

impl SetupPhase {
    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

pub trait SetupObserver: Send + Sync {
    fn phase(&self, _phase: SetupPhase, _file: Option<&str>) {}
    fn bytes(&self, _file: &str, _done: u64, _total: Option<u64>) {}
    fn cancelled(&self) -> bool {
        false
    }
    fn available_bytes(&self, dir: &Path) -> Option<u64> {
        fs4::available_space(dir).ok()
    }
}

pub struct NoopObserver;

impl SetupObserver for NoopObserver {}

pub fn cancelled_error() -> HarnessError {
    HarnessError::Cancelled {
        reason: "model setup was cancelled".into(),
    }
}

pub trait ModelFetcher: Send + Sync {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
    ) -> BoxFuture<'a, HarnessResult<u64>>;

    fn fetch_observed<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
        _file: &'a str,
        _observer: &'a dyn SetupObserver,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        self.fetch(url, destination)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupFile {
    pub path: String,
    pub url: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSpec {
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
    #[serde(default)]
    pub text_output: Option<String>,
    #[serde(default)]
    pub image: Option<ImagePreprocess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<CaptionConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<GenerationConfig>,
    pub files: Vec<SetupFile>,
}

impl ModelSpec {
    pub fn manifest(&self) -> ModelManifest {
        ModelManifest {
            name: self.name.clone(),
            kind: self.kind,
            dimensions: self.dimensions,
            max_length: self.max_length,
            pooling: self.pooling,
            query_prefix: self.query_prefix.clone(),
            document_prefix: self.document_prefix.clone(),
            output: self.output.clone(),
            text_output: self.text_output.clone(),
            image: self.image.clone(),
            caption: self.caption.clone(),
            generation: self.generation.clone(),
            files: self
                .files
                .iter()
                .map(|file| ManifestFile {
                    path: file.path.clone(),
                    sha256: file.sha256.to_ascii_lowercase(),
                })
                .collect(),
        }
    }

    pub fn declared_bytes(&self) -> u64 {
        self.files
            .iter()
            .filter_map(|file| file.size)
            .fold(0_u64, u64::saturating_add)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupReport {
    pub name: String,
    pub kind: ModelKind,
    pub directory: String,
    pub files: Vec<ManifestFile>,
    pub bytes: u64,
    pub replaced: bool,
}

struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> HarnessResult<T> + Send + 'static,
) -> HarnessResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| HarnessError::internal(format!("model setup task: {error}")))?
}

fn install(staging: &Path, target: &Path, backup: &Path) -> HarnessResult<bool> {
    let replaced = target.exists();
    if replaced {
        std::fs::rename(target, backup)
            .map_err(|error| storage_error(&target.display().to_string(), error))?;
    }
    if let Err(error) = std::fs::rename(staging, target) {
        if replaced {
            let _ = std::fs::rename(backup, target);
        }
        return Err(storage_error(&target.display().to_string(), error));
    }
    if replaced {
        let _ = std::fs::remove_dir_all(backup);
    }
    Ok(replaced)
}

pub fn validate_spec(spec: &ModelSpec) -> HarnessResult<ModelManifest> {
    let manifest = spec.manifest();
    manifest.validate()?;
    for file in &spec.files {
        if file.url.trim().is_empty() {
            return Err(HarnessError::invalid(format!("{} has no url", file.path)));
        }
        if !valid_sha256(&file.sha256.to_ascii_lowercase()) {
            return Err(HarnessError::invalid(format!(
                "{} needs a 64-character hex SHA-256",
                file.path
            )));
        }
    }
    Ok(manifest)
}

pub fn preflight_disk(
    spec: &ModelSpec,
    models_dir: &Path,
    observer: &dyn SetupObserver,
) -> HarnessResult<()> {
    let declared = spec.declared_bytes();
    if declared == 0 {
        return Ok(());
    }
    let needed = declared.saturating_add(DISK_MARGIN_BYTES);
    match observer.available_bytes(models_dir) {
        Some(available) if available < needed => Err(HarnessError::BudgetExceeded {
            budget: "disk_space".into(),
            limit: available,
            requested: needed,
        }),
        _ => Ok(()),
    }
}

fn check_cancel(observer: &dyn SetupObserver) -> HarnessResult<()> {
    if observer.cancelled() {
        return Err(cancelled_error());
    }
    Ok(())
}

pub async fn setup_model(
    spec: &ModelSpec,
    models_dir: &Path,
    fetcher: &dyn ModelFetcher,
) -> HarnessResult<SetupReport> {
    setup_model_observed(spec, models_dir, fetcher, &NoopObserver).await
}

pub async fn setup_model_observed(
    spec: &ModelSpec,
    models_dir: &Path,
    fetcher: &dyn ModelFetcher,
    observer: &dyn SetupObserver,
) -> HarnessResult<SetupReport> {
    let manifest = validate_spec(spec)?;
    std::fs::create_dir_all(models_dir)
        .map_err(|error| storage_error(&models_dir.display().to_string(), error))?;
    observer.phase(SetupPhase::Preflight, None);
    preflight_disk(spec, models_dir, observer)?;
    check_cancel(observer)?;
    let tag = nonce();
    let staging = models_dir.join(format!(".staging-{}-{tag}", manifest.name));
    std::fs::create_dir(&staging)
        .map_err(|error| storage_error(&staging.display().to_string(), error))?;
    let mut guard = StagingGuard {
        path: staging.clone(),
        armed: true,
    };
    let mut bytes = 0_u64;
    for (file, declared) in spec.files.iter().zip(&manifest.files) {
        check_cancel(observer)?;
        observer.phase(SetupPhase::Downloading, Some(&file.path));
        let destination = staging.join(&file.path);
        let partial = staging.join(format!("{}{PART_SUFFIX}", file.path));
        fetcher
            .fetch_observed(&file.url, &partial, &file.path, observer)
            .await?;
        check_cancel(observer)?;
        observer.phase(SetupPhase::Verifying, Some(&file.path));
        let hashed = partial.clone();
        let (found, size) = blocking(move || sha256_file(&hashed)).await?;
        if found != declared.sha256 {
            let _ = std::fs::remove_file(&partial);
            return Err(mismatch(&file.path, &declared.sha256, &found));
        }
        std::fs::rename(&partial, &destination)
            .map_err(|error| storage_error(&destination.display().to_string(), error))?;
        bytes = bytes.saturating_add(size);
    }
    check_cancel(observer)?;
    observer.phase(SetupPhase::Installing, None);
    let text = serde_json::to_string_pretty(&manifest)
        .map_err(|error| HarnessError::internal(format!("manifest: {error}")))?;
    std::fs::write(staging.join(MANIFEST_FILE), text)
        .map_err(|error| storage_error(MANIFEST_FILE, error))?;
    let kind = manifest.kind;
    let verify_dir = staging.clone();
    blocking(move || load_verified(&verify_dir, kind).map(|_| ())).await?;
    let target = models_dir.join(&manifest.name);
    let backup = models_dir.join(format!(".previous-{}-{tag}", manifest.name));
    let replaced = install(&staging, &target, &backup)?;
    guard.armed = false;
    observer.phase(SetupPhase::Done, None);
    Ok(SetupReport {
        name: manifest.name.clone(),
        kind,
        directory: target.to_string_lossy().into_owned(),
        files: manifest.files,
        bytes,
        replaced,
    })
}
