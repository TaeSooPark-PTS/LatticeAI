//! Speech models: what is known, what is installed, and how one gets here when it is asked for.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lattice_backends::speech::{whisper_dir, whisper_model};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_inferd::daemon::{InstalledEngines, SpeechEngines};
use lattice_inferd::models::{known, KnownModel, Origin, Pin, MANIFEST_FILE};
use lattice_inferd::tasks::TASKS;
use lattice_rag::onnx::ModelFetcher;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const ARCHIVE: &str = "archive";

#[derive(Default)]
struct Job {
    done: AtomicU64,
    error: Mutex<Option<String>>,
}

/// The models of this installation.
#[derive(Clone)]
pub struct Models {
    root: PathBuf,
    /// Where the voice memos look for the same recognizers.
    memos: PathBuf,
    /// Installations that run, or that failed.
    jobs: Arc<Mutex<HashMap<String, Arc<Job>>>>,
}

fn storage(path: &Path, error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Storage {
        detail: format!("{}: {error}", path.display()),
    }
}

fn digest_of(mut reader: impl Read) -> std::io::Result<String> {
    let mut digest = Sha256::new();
    let mut chunk = vec![0_u8; 1 << 20];
    loop {
        match reader.read(&mut chunk)? {
            0 => break,
            count => digest.update(&chunk[..count]),
        }
    }
    Ok(lattice_base::runtime::hex_lower(&digest.finalize()))
}

/// Refuses a file whose content is not the one that was checked.
fn verify(path: &Path, expected: &str) -> HarnessResult<()> {
    let file = std::fs::File::open(path).map_err(|error| storage(path, error))?;
    if digest_of(file).map_err(|error| storage(path, error))? == expected {
        return Ok(());
    }
    Err(HarnessError::invalid(
        "the downloaded model is not the one that was checked, so it was thrown away",
    ))
}

/// Takes the pinned members out of an archive. No other name of the archive is used.
fn unpack(archive: &Path, folder: &Path, pins: &[Pin]) -> HarnessResult<()> {
    let file = std::fs::File::open(archive).map_err(|error| storage(archive, error))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|error| storage(archive, error))?;
    for pin in pins {
        let member = zip
            .by_name(pin.member)
            .map_err(|error| storage(archive, error))?;
        let path = folder.join(pin.path);
        let mut out = std::fs::File::create(&path).map_err(|error| storage(&path, error))?;
        std::io::copy(&mut member.take(pin.size + 1), &mut out)
            .map_err(|error| storage(&path, error))?;
    }
    Ok(())
}

/// Shares one file between two places, or copies it where links do not work.
fn share(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        return Ok(());
    }
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::hard_link(from, to).or_else(|_| std::fs::copy(from, to).map(drop))
}

/// Where the models of this installation are kept.
pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("speech")
}

impl Models {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            root: folder(data_dir),
            memos: whisper_dir(data_dir),
            jobs: Arc::default(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn job(&self, name: &str) -> Option<Arc<Job>> {
        let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.get(name).cloned()
    }

    /// Every known model with its state, for the screen.
    pub fn list(&self) -> Vec<Value> {
        InstalledEngines::new(self.root.clone())
            .models()
            .into_iter()
            .map(|model| {
                let bytes: u64 =
                    known(&model.name).map_or(0, |known| known.pins.iter().map(|p| p.size).sum());
                let job = self.job(&model.name);
                let error = job.as_ref().and_then(|job| {
                    let error = job.error.lock().unwrap_or_else(PoisonError::into_inner);
                    error.clone()
                });
                let done = job
                    .filter(|_| error.is_none())
                    .map(|job| job.done.load(Ordering::Relaxed));
                let mut shown = json!(model);
                shown["bytes"] = json!(bytes);
                shown["installing"] = json!(done);
                shown["error"] = json!(error);
                let tasks = TASKS.iter().filter(|task| task.model == model.name);
                shown["tasks"] = json!(tasks.map(|task| task.name).collect::<Vec<_>>());
                shown
            })
            .collect()
    }

    /// Starts an installation. Returns false when it is running already.
    pub fn begin(&self, name: &str) -> bool {
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let running = jobs.get(name).is_some_and(|job| {
            job.error
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        });
        if !running {
            jobs.insert(name.to_owned(), Arc::default());
        }
        !running
    }

    /// Finishes what [`Self::begin`] started.
    pub async fn install(&self, model: &'static KnownModel, fetcher: &dyn ModelFetcher) {
        let outcome = self.fetch(model, fetcher).await;
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        match outcome {
            Ok(()) => {
                jobs.remove(model.name);
            }
            Err(error) => {
                tracing::warn!("the speech model {} is not installed: {error}", model.name);
                if let Some(job) = jobs.get(model.name) {
                    let mut told = job.error.lock().unwrap_or_else(PoisonError::into_inner);
                    told.replace(error.to_string());
                }
            }
        }
    }

    async fn fetch(
        &self,
        model: &'static KnownModel,
        fetcher: &dyn ModelFetcher,
    ) -> HarnessResult<()> {
        std::fs::create_dir_all(&self.root).map_err(|error| storage(&self.root, error))?;
        let folder = tempfile::Builder::new()
            .prefix(".installing-")
            .tempdir_in(&self.root)
            .map_err(|error| storage(&self.root, error))?;
        let job = self.job(model.name).unwrap_or_default();
        match model.origin {
            Origin::Archive { url, .. } => {
                let path = folder.path().join(ARCHIVE);
                let size = fetcher.fetch(url, &path).await?;
                job.done.store(size, Ordering::Relaxed);
            }
            Origin::HuggingFace { repo, revision } => {
                for pin in model.pins {
                    let path = folder.path().join(pin.path);
                    if self.reuse(model, &path) {
                        continue;
                    }
                    let member = pin.member;
                    let url = format!("https://huggingface.co/{repo}/resolve/{revision}/{member}");
                    let size = fetcher.fetch(&url, &path).await?;
                    job.done.fetch_add(size, Ordering::Relaxed);
                }
            }
        }
        let own = self.clone();
        tokio::task::spawn_blocking(move || own.settle(model, folder))
            .await
            .map_err(|error| HarnessError::internal(error.to_string()))?
    }

    /// Takes the recognizer of the voice memos when it is here already.
    fn reuse(&self, model: &KnownModel, path: &Path) -> bool {
        whisper_model(model.name)
            .map(|memo| memo.path_in(&self.memos))
            .filter(|memo| memo.is_file())
            .is_some_and(|memo| share(&memo, path).is_ok())
    }

    /// Checks what was fetched and gives it its place.
    fn settle(&self, model: &KnownModel, folder: tempfile::TempDir) -> HarnessResult<()> {
        if let Origin::Archive { sha256, .. } = model.origin {
            let archive = folder.path().join(ARCHIVE);
            verify(&archive, sha256)?;
            unpack(&archive, folder.path(), model.pins)?;
            std::fs::remove_file(&archive).map_err(|error| storage(&archive, error))?;
        }
        for pin in model.pins {
            verify(&folder.path().join(pin.path), pin.sha256)?;
        }
        let manifest = folder.path().join(MANIFEST_FILE);
        let text = serde_json::to_vec_pretty(&model.manifest())
            .map_err(|error| HarnessError::internal(error.to_string()))?;
        std::fs::write(&manifest, text).map_err(|error| storage(&manifest, error))?;
        self.remove(model)?;
        let place = self.root.join(model.name);
        std::fs::rename(folder.path(), &place).map_err(|error| storage(&place, error))?;
        if let (Some(memo), [pin]) = (whisper_model(model.name), model.pins) {
            let memo = memo.path_in(&self.memos);
            if let Err(error) = share(&place.join(pin.path), &memo) {
                tracing::warn!("voice memos cannot use {}: {error}", model.name);
            }
        }
        Ok(())
    }

    pub fn remove(&self, model: &KnownModel) -> HarnessResult<()> {
        let place = self.root.join(model.name);
        match std::fs::remove_dir_all(&place) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(storage(&place, error))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use lattice_harness_api::BoxFuture;
    use lattice_inferd::models::SpeechModelKind;

    use super::*;

    /// Gives the same bytes for every address and remembers the addresses.
    struct Shelf(Vec<u8>, Mutex<Vec<String>>);

    impl ModelFetcher for Shelf {
        fn fetch<'a>(
            &'a self,
            url: &'a str,
            destination: &'a Path,
        ) -> BoxFuture<'a, HarnessResult<u64>> {
            Box::pin(async move {
                self.1.lock().expect("lock").push(url.into());
                std::fs::write(destination, &self.0)
                    .map_err(|error| storage(destination, error))?;
                Ok(self.0.len() as u64)
            })
        }
    }

    fn leak(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    fn sum(bytes: &[u8]) -> &'static str {
        leak(digest_of(bytes).expect("digest"))
    }

    fn model(origin: Origin, member: &'static str, bytes: &[u8]) -> &'static KnownModel {
        Box::leak(Box::new(KnownModel {
            name: "small-test",
            title: "Test",
            kind: SpeechModelKind::VoiceActivity,
            license: "MIT",
            source: "https://example.test",
            languages: &[],
            origin,
            notice: None,
            pins: Box::leak(Box::new([Pin {
                path: "vad.onnx",
                member,
                sha256: sum(bytes),
                size: bytes.len() as u64,
            }])),
        }))
    }

    #[tokio::test]
    async fn an_archive_gives_only_its_checked_member() {
        let folder = tempfile::tempdir().expect("folder");
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, content) in [("a/model", b"weights".as_slice()), ("../out", b"bad")] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("entry");
            zip.write_all(content).expect("content");
        }
        let archive = zip.finish().expect("zip").into_inner();
        let origin = Origin::Archive {
            url: "https://example.test/a.zip",
            sha256: sum(&archive),
        };
        let models = Models::new(folder.path());
        let good = model(origin, "a/model", b"weights");
        assert!(models.begin(good.name) && !models.begin(good.name));
        models
            .install(good, &Shelf(archive.clone(), Mutex::default()))
            .await;
        let place = models.root().join("small-test");
        assert_eq!(
            std::fs::read(place.join("vad.onnx")).expect("model"),
            b"weights"
        );
        assert_eq!(std::fs::read_dir(&place).expect("folder").count(), 2);
        assert_eq!(std::fs::read_dir(models.root()).expect("folder").count(), 1);
        models.remove(good).expect("remove");

        let wrong = model(origin, "a/model", b"others");
        models.begin(wrong.name);
        models
            .install(wrong, &Shelf(archive, Mutex::default()))
            .await;
        assert!(!place.exists());
        let told = models.job("small-test").expect("job");
        assert!(told.error.lock().expect("lock").is_some());
        assert!(models.begin("small-test"));
    }

    #[tokio::test]
    async fn files_of_a_repository_are_fetched_at_their_revision() {
        let folder = tempfile::tempdir().expect("folder");
        let origin = Origin::HuggingFace {
            repo: "who/what",
            revision: "abc",
        };
        let models = Models::new(folder.path());
        let shelf = Shelf(b"weights".to_vec(), Mutex::default());
        let found = model(origin, "sub/m.bin", b"weights");
        models.begin(found.name);
        models.install(found, &shelf).await;
        assert!(models.root().join("small-test/vad.onnx").is_file());
        assert_eq!(
            *shelf.1.lock().expect("lock"),
            ["https://huggingface.co/who/what/resolve/abc/sub/m.bin"]
        );
    }

    #[test]
    fn every_known_model_is_listed_with_its_size() {
        let folder = tempfile::tempdir().expect("folder");
        let list = Models::new(folder.path()).list();
        let whisper = list
            .iter()
            .find(|model| model["name"] == "whisper-base")
            .expect("whisper");
        assert_eq!(whisper["bytes"], 147_951_465);
        assert_eq!(whisper["installed"], false);
        assert_eq!(whisper["installing"], Value::Null);
    }
}
