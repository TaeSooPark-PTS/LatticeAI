//! Speech models on disk: which are known, under which licence, and proof that the files are
//! the ones that were checked. Installing them is the application's work, never this crate's.

use std::fmt::Write as _;
use std::path::Path;

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::asr::{DECODER_FILE, ENCODER_FILE, VOCABULARY_FILE, WEIGHTS_FILE};
use crate::tasks::{
    EMBEDDING_FILE, ENHANCER_FILE, ENHANCER_MODEL, FORMULA_DECODER_FILE, FORMULA_ENCODER_FILE,
    FORMULA_MODEL, READER_FILE, READER_MODEL, SPEAKER_MODEL, SYMBOLS_FILE, TOKENS_FILE,
};
use crate::tts::{
    DURATION_FILE, INDEX_FILE, LANGUAGES, SPEECH_FILE, STEPS_FILE, STYLE_FILE, TEXT_FILE,
};

pub const MANIFEST_FILE: &str = "manifest.json";
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechModelKind {
    VoiceActivity,
    Recognition,
    Synthesis,
    /// Does work for packs, by the names in [`crate::tasks`].
    Pack,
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

/// Where the exact bytes of the pinned files are published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A ZIP archive. The pins name its members.
    Archive {
        url: &'static str,
        sha256: &'static str,
    },
    /// A Hugging Face repository. The pins name its files.
    HuggingFace {
        repo: &'static str,
        revision: &'static str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    /// The name of the file in an installed model.
    pub path: &'static str,
    /// Its name at the origin.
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
    pub origin: Origin,
    /// What the user must be shown before the model is installed.
    pub notice: Option<&'static str>,
    pub pins: &'static [Pin],
}

pub const VAD_FILE: &str = "vad.onnx";
pub const SILERO_MODEL: &str = "silero-vad-6.3-16k";

pub const KNOWN: &[KnownModel] = &[
    SILERO,
    WHISPER_BASE,
    WHISPER_SMALL,
    MOONSHINE_TINY_EN,
    SUPERTONIC_3,
    WESPEAKER,
    GTCRN,
    PP_OCR_KOREAN,
    TEXTELLER,
];

const SILERO: KnownModel = KnownModel {
    name: SILERO_MODEL,
    title: "Silero VAD 6.3 (16 kHz)",
    kind: SpeechModelKind::VoiceActivity,
    license: "MIT",
    source: "https://github.com/snakers4/silero-vad",
    languages: &[],
    notice: None,
    origin: Origin::Archive {
        url: "https://files.pythonhosted.org/packages/45/e4/5b8e7edbd7dd64c56a5f2b6794cef3479a9cf6953cd369386a94e5a45f21/silero_vad-6.3-py3-none-any.whl",
        sha256: "4ac390372ab796e13051684f3f61bb87e2ee49ed947626285f4d55a19e6a3b90",
    },
    pins: &[Pin {
        path: VAD_FILE,
        member: "silero_vad/data/silero_vad_16k_op15.onnx",
        sha256: "59892301a48e373121ff29ef512598b4e5ff7ebba1a461e05d490fb3c21b354b",
        size: 1_250_932,
    }],
};

const WHISPER_SOURCE: &str = "https://github.com/ggml-org/whisper.cpp";
const WHISPER_ORIGIN: Origin = Origin::HuggingFace {
    repo: "ggerganov/whisper.cpp",
    revision: "5359861c739e955e79d9a303bcbc70fb988958b1",
};
/// The languages of the application that these models understand. They know many more.
const WHISPER_LANGUAGES: &[&str] = &["ko", "en", "ja", "zh", "de", "fr", "es"];

const WHISPER_BASE: KnownModel = KnownModel {
    name: "whisper-base",
    title: "Whisper Base (Korean, English and others)",
    kind: SpeechModelKind::Recognition,
    license: "MIT",
    source: WHISPER_SOURCE,
    languages: WHISPER_LANGUAGES,
    notice: None,
    origin: WHISPER_ORIGIN,
    pins: &[Pin {
        path: WEIGHTS_FILE,
        member: "ggml-base.bin",
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        size: 147_951_465,
    }],
};

const WHISPER_SMALL: KnownModel = KnownModel {
    name: "whisper-small",
    title: "Whisper Small (more exact, slower)",
    pins: &[Pin {
        path: WEIGHTS_FILE,
        member: "ggml-small.bin",
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        size: 487_601_967,
    }],
    ..WHISPER_BASE
};

const MOONSHINE_TINY_EN: KnownModel = KnownModel {
    name: "moonshine-tiny-en",
    title: "Moonshine Tiny (English)",
    kind: SpeechModelKind::Recognition,
    license: "MIT",
    source: "https://github.com/moonshine-ai/moonshine",
    languages: &["en"],
    notice: None,
    origin: Origin::Archive {
        url: "https://files.pythonhosted.org/packages/b2/e4/9807c65eaa6280f7eccc29bd04f5762406383e404313859f12a2b8899d19/moonshine_voice-0.0.67-py3-none-manylinux_2_34_x86_64.whl",
        sha256: "d3aca2e41239e66b559c92ce134a35d6cfed9198d96b0bc4519a4c184c338c28",
    },
    pins: &[
        Pin {
            path: ENCODER_FILE,
            member: "moonshine_voice/assets/tiny-en/encoder_model.ort",
            sha256: "94e90a4654fc45cdfedb77c4c08e1739f48862998e58fada384b25118134f221",
            size: 13_281_600,
        },
        Pin {
            path: DECODER_FILE,
            member: "moonshine_voice/assets/tiny-en/decoder_model_merged.ort",
            sha256: "cf524c4862d36e9e5ab032eddc73637efd822d70e868ac575cf1a46e1e4708a0",
            size: 30_412_256,
        },
        Pin {
            path: VOCABULARY_FILE,
            member: "moonshine_voice/assets/tiny-en/tokenizer.bin",
            sha256: "6884b35fd6377d4c4d32336a0bc152f36b64d1e45b6503683cdc238250a8472d",
            size: 249_974,
        },
    ],
};

const SUPERTONIC_3: KnownModel = KnownModel {
    name: "supertonic-3-int8",
    title: "Supertonic 3 (31 languages, 8 bit)",
    kind: SpeechModelKind::Synthesis,
    license: "BigScience Open RAIL-M",
    source: "https://huggingface.co/Supertone/supertonic-3",
    languages: LANGUAGES,
    notice: Some(
        "The licence forbids some uses, among them passing off generated speech as a real \
         person's and harming others. Say that the speech is generated wherever it is shared.",
    ),
    origin: Origin::HuggingFace {
        repo: "csukuangfj2/sherpa-onnx-supertonic-3-tts-int8-2026-05-11",
        revision: "main",
    },
    pins: &[
        Pin {
            path: DURATION_FILE,
            member: "duration_predictor.int8.onnx",
            sha256: "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db",
            size: 3_700_147,
        },
        Pin {
            path: TEXT_FILE,
            member: "text_encoder.int8.onnx",
            sha256: "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff",
            size: 36_416_150,
        },
        Pin {
            path: STEPS_FILE,
            member: "vector_estimator.int8.onnx",
            sha256: "20cd86fa5c6effedfda0e7cffe5b0569ca401c440a0c3a1d72bf39286c0db3fd",
            size: 78_400_833,
        },
        Pin {
            path: SPEECH_FILE,
            member: "vocoder.int8.onnx",
            sha256: "e923d60f53f95eb1ce235f1dc33ec56d9c057823c96fa6f8acf98f32b0da6152",
            size: 25_991_073,
        },
        Pin {
            path: INDEX_FILE,
            member: "unicode_indexer.bin",
            sha256: "8402ca48e5189a8950138580b0fff64db6f072f24ac07cd54ba8b2fbb9883b30",
            size: 262_144,
        },
        Pin {
            path: STYLE_FILE,
            member: "voice.bin",
            sha256: "67d5209b0ee8ce6c74105ffbe12fe6a7628aea3b4ba2fcb308a4a67938a93ce8",
            size: 517_168,
        },
    ],
};

const WESPEAKER: KnownModel = KnownModel {
    name: SPEAKER_MODEL,
    title: "Voice comparison for speaker separation",
    kind: SpeechModelKind::Pack,
    license: "CC-BY-4.0",
    source: "https://github.com/wenet-e2e/wespeaker",
    languages: &[],
    notice: None,
    origin: Origin::HuggingFace {
        repo: "Wespeaker/wespeaker-voxceleb-resnet34-LM",
        revision: "f0c48c298fd835726c27956a5d617bad7115627e",
    },
    pins: &[Pin {
        path: EMBEDDING_FILE,
        member: "voxceleb_resnet34_LM.onnx",
        sha256: "7bb2f06e9df17cdf1ef14ee8a15ab08ed28e8d0ef5054ee135741560df2ec068",
        size: 26_530_309,
    }],
};

const GTCRN: KnownModel = KnownModel {
    name: ENHANCER_MODEL,
    title: "GTCRN speech cleaning (16 kHz)",
    kind: SpeechModelKind::Pack,
    license: "MIT",
    source: "https://github.com/Xiaobin-Rong/gtcrn",
    languages: &[],
    notice: None,
    origin: Origin::HuggingFace {
        repo: "OpenVoiceOS-Model-Exports/gtcrn",
        revision: "2b680bfb7d1a43ba99adb15c3468697699d9af03",
    },
    pins: &[Pin {
        path: ENHANCER_FILE,
        member: "gtcrn_simple.onnx",
        sha256: "e77603ac0c23dac3227dd2d7135b3a585cbee2679048aecfa886657d3ae1b534",
        size: 535_638,
    }],
};

const PP_OCR_KOREAN: KnownModel = KnownModel {
    name: READER_MODEL,
    title: "PP-OCRv5 line reading (Korean, English)",
    kind: SpeechModelKind::Pack,
    license: "Apache-2.0",
    source: "https://github.com/PaddlePaddle/PaddleOCR",
    languages: &["ko", "en"],
    notice: None,
    origin: Origin::HuggingFace {
        repo: "PaddlePaddle/korean_PP-OCRv5_mobile_rec_onnx",
        revision: "5c6f574b8e2230adf4287b33e736d71b9fabd28e",
    },
    pins: &[
        Pin {
            path: READER_FILE,
            member: "inference.onnx",
            sha256: "92f0b7785e64fc9090106a241cf4c1eb97472824558272751b88a2a4476d3a08",
            size: 13_418_787,
        },
        Pin {
            path: SYMBOLS_FILE,
            member: "inference.yml",
            sha256: "f757fa1c40e99edcf27e9cce879b93eb2a51fa46f5ef39095689b8c37dd75998",
            size: 96_039,
        },
    ],
};

const TEXTELLER: KnownModel = KnownModel {
    name: FORMULA_MODEL,
    title: "TexTeller 3 formula reading (LaTeX)",
    kind: SpeechModelKind::Pack,
    license: "Apache-2.0",
    source: "https://github.com/OleehyO/TexTeller",
    languages: &[],
    notice: None,
    origin: Origin::HuggingFace {
        repo: "Ji-Ha/TexTeller3-ONNX-dynamic",
        revision: "1004f7549431b3974bcdf399cdd22e3e6d93ea78",
    },
    pins: &[
        Pin {
            path: FORMULA_ENCODER_FILE,
            member: "onnx/encoder_model_int8.onnx",
            sha256: "f6757c000c4cda7f6286a999193446b6618735e97cf2b46b8e0d62e51cfc71a8",
            size: 88_254_758,
        },
        Pin {
            path: FORMULA_DECODER_FILE,
            member: "onnx/decoder_model_merged_int8.onnx",
            sha256: "2590040b23aa50e76af8ad6c211edd34c1ed47439e31fd7b4ff935051b2efcac",
            size: 229_322_140,
        },
        Pin {
            path: TOKENS_FILE,
            member: "tokenizer.json",
            sha256: "ec4ca954798a092faf6fefcfa47fb5f85d76cdf6ab170b624ae1a683d53dae14",
            size: 1_370_259,
        },
    ],
};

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

/// Whether this names one file or folder and nothing outside of it.
pub fn plain_name(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 128
        && !path.starts_with('.')
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Writes bytes as lower-case hexadecimal.
pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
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

    pub fn has(&self, name: &str) -> bool {
        self.manifest.files.iter().any(|file| file.path == name)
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
            if let Origin::Archive { url, sha256 } = model.origin {
                assert!(url.starts_with("https://") && sha256.len() == 64);
            }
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
