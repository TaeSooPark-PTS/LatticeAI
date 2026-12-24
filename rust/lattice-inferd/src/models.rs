//! Speech models on disk: which are known, under which licence, and proof that the files are
//! the ones that were checked. Installing them is the application's work, never this crate's.

use std::fmt::Write as _;
use std::path::Path;

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MANIFEST_FILE: &str = "manifest.json";
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechModelKind {
    VoiceActivity,
}

/// One file of a model, with the checksum it must have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    pub path: String,
    pub sha256: String,
}

/// The `manifest.json` beside an installed model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechManifest {
    pub name: String,
    pub kind: SpeechModelKind,
    pub license: String,
    pub source: String,
    pub files: Vec<ModelFile>,
}

/// A published archive that holds the exact bytes of a pinned file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub url: &'static str,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    /// The name of the file in an installed model.
    pub path: &'static str,
    /// Its name in the archive.
    pub member: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

/// A model that was checked with this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownModel {
    pub name: &'static str,
    pub title: &'static str,
    pub kind: SpeechModelKind,
    pub license: &'static str,
    pub source: &'static str,
    pub languages: &'static [&'static str],
    pub archive: Archive,
    pub pins: &'static [Pin],
}

pub const VAD_FILE: &str = "vad.onnx";

pub const KNOWN: &[KnownModel] = &[KnownModel {
    name: "silero-vad-6.3-16k",
    title: "Silero VAD 6.3 (16 kHz)",
    kind: SpeechModelKind::VoiceActivity,
    license: "MIT",
    source: "https://github.com/snakers4/silero-vad",
    languages: &[],
    archive: Archive {
        url: "https://files.pythonhosted.org/packages/45/e4/5b8e7edbd7dd64c56a5f2b6794cef3479a9cf6953cd369386a94e5a45f21/silero_vad-6.3-py3-none-any.whl",
        sha256: "4ac390372ab796e13051684f3f61bb87e2ee49ed947626285f4d55a19e6a3b90",
    },
    pins: &[Pin {
        path: VAD_FILE,
        member: "silero_vad/data/silero_vad_16k_op15.onnx",
        sha256: "59892301a48e373121ff29ef512598b4e5ff7ebba1a461e05d490fb3c21b354b",
        size: 1_250_932,
    }],
}];

impl KnownModel {
    pub fn manifest(&self) -> SpeechManifest {
        SpeechManifest {
            name: self.name.into(),
            kind: self.kind,
            license: self.license.into(),
            source: self.source.into(),
            files: self
                .pins
                .iter()
                .map(|pin| ModelFile {
                    path: pin.path.into(),
                    sha256: pin.sha256.into(),
                })
                .collect(),
        }
    }
}

pub fn known(name: &str) -> Option<&'static KnownModel> {
    KNOWN.iter().find(|model| model.name == name)
}

fn plain_name(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 128
        && !path.starts_with('.')
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn unreadable(path: &Path, error: &std::io::Error) -> HarnessError {
    HarnessError::unsupported(format!("speech model file {}: {error}", path.display()))
}

/// An installed model whose files are read only after their checksums hold.
#[derive(Debug, Clone)]
pub struct InstalledModel {
    dir: std::path::PathBuf,
    manifest: SpeechManifest,
}

impl InstalledModel {
    /// Reads the manifest in `dir`. A model of a known name must have the known checksums.
    pub fn open(dir: &Path, kind: SpeechModelKind) -> HarnessResult<Self> {
        let path = dir.join(MANIFEST_FILE);
        let size = std::fs::metadata(&path)
            .map_err(|error| unreadable(&path, &error))?
            .len();
        if size > MAX_MANIFEST_BYTES {
            return Err(HarnessError::invalid(
                "a speech model manifest is too large",
            ));
        }
        let text = std::fs::read(&path).map_err(|error| unreadable(&path, &error))?;
        let manifest: SpeechManifest = serde_json::from_slice(&text).map_err(|error| {
            HarnessError::invalid(format!("speech model manifest {}: {error}", path.display()))
        })?;
        if manifest.kind != kind {
            return Err(HarnessError::invalid(format!(
                "{} is not a model of the kind {kind:?}",
                manifest.name
            )));
        }
        if manifest.files.iter().any(|file| !plain_name(&file.path)) {
            return Err(HarnessError::invalid(format!(
                "{} names a file outside its folder",
                manifest.name
            )));
        }
        if known(&manifest.name).is_some_and(|model| model.manifest().files != manifest.files) {
            return Err(HarnessError::invalid(format!(
                "{} does not hold the files that were checked under this name",
                manifest.name
            )));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            manifest,
        })
    }

    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// Reads one file. Its bytes are refused when the checksum differs.
    pub fn read(&self, name: &str) -> HarnessResult<Vec<u8>> {
        let file = self
            .manifest
            .files
            .iter()
            .find(|file| file.path == name)
            .ok_or_else(|| {
                HarnessError::invalid(format!("{} has no file {name}", self.manifest.name))
            })?;
        let path = self.dir.join(&file.path);
        let bytes = std::fs::read(&path).map_err(|error| unreadable(&path, &error))?;
        if sha256_hex(&bytes) != file.sha256.to_ascii_lowercase() {
            return Err(HarnessError::invalid(format!(
                "the checksum of {name} in {} differs, so the model is refused",
                self.manifest.name
            )));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(dir: &Path, manifest: &SpeechManifest) {
        let text = serde_json::to_vec(manifest).expect("manifest");
        std::fs::write(dir.join(MANIFEST_FILE), text).expect("write");
    }

    fn manifest(path: &str, bytes: &[u8]) -> SpeechManifest {
        SpeechManifest {
            name: "own".into(),
            kind: SpeechModelKind::VoiceActivity,
            license: "MIT".into(),
            source: "test".into(),
            files: vec![ModelFile {
                path: path.into(),
                sha256: sha256_hex(bytes),
            }],
        }
    }

    #[test]
    fn known_models_are_pinned_and_licensed() {
        for model in KNOWN {
            assert!(!model.license.is_empty() && model.source.starts_with("https://"));
            assert!(model.archive.url.starts_with("https://"));
            assert_eq!(model.archive.sha256.len(), 64);
            for pin in model.pins {
                assert!(plain_name(pin.path) && pin.size > 0);
                assert_eq!(pin.sha256.len(), 64);
            }
        }
    }

    #[test]
    fn a_changed_file_is_refused() {
        let dir = tempfile::tempdir().expect("dir");
        install(dir.path(), &manifest(VAD_FILE, b"model"));
        std::fs::write(dir.path().join(VAD_FILE), b"model").expect("write");
        let model =
            InstalledModel::open(dir.path(), SpeechModelKind::VoiceActivity).expect("model");
        assert_eq!(model.read(VAD_FILE).expect("bytes"), b"model");
        assert!(model.read("other").is_err());
        std::fs::write(dir.path().join(VAD_FILE), b"changed").expect("write");
        assert!(model.read(VAD_FILE).is_err());
    }

    #[test]
    fn a_manifest_cannot_leave_its_folder_or_borrow_a_known_name() {
        let dir = tempfile::tempdir().expect("dir");
        install(dir.path(), &manifest("../secret", b""));
        assert!(InstalledModel::open(dir.path(), SpeechModelKind::VoiceActivity).is_err());
        let mut borrowed = manifest(VAD_FILE, b"other");
        borrowed.name = KNOWN[0].name.into();
        install(dir.path(), &borrowed);
        assert!(InstalledModel::open(dir.path(), SpeechModelKind::VoiceActivity).is_err());
    }
}
