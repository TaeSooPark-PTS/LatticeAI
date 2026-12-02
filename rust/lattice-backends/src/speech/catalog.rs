use std::path::{Path, PathBuf};

pub const WHISPER_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";
pub const WHISPER_MODEL_ENV: &str = "LATTICEAI_WHISPER_MODEL";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WhisperModel {
    pub id: &'static str,
    pub file: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
    pub multilingual: bool,
}

pub const WHISPER_MODELS: &[WhisperModel] = &[
    WhisperModel {
        id: "whisper-tiny",
        file: "ggml-tiny.bin",
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        bytes: 77_691_713,
        multilingual: true,
    },
    WhisperModel {
        id: "whisper-base",
        file: "ggml-base.bin",
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        bytes: 147_951_465,
        multilingual: true,
    },
    WhisperModel {
        id: "whisper-small",
        file: "ggml-small.bin",
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        bytes: 487_601_967,
        multilingual: true,
    },
];

pub const DEFAULT_WHISPER_MODEL: &str = "whisper-base";

impl WhisperModel {
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/{WHISPER_REVISION}/{}",
            self.file
        )
    }

    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(self.file)
    }

    pub fn resident_estimate(&self) -> u64 {
        self.bytes + self.bytes / 4 + 64 * 1024 * 1024
    }
}

pub fn whisper_model(id: &str) -> Option<&'static WhisperModel> {
    let wanted = id.trim().to_ascii_lowercase();
    let wanted = wanted.strip_prefix("whisper-").unwrap_or(&wanted);
    WHISPER_MODELS
        .iter()
        .find(|model| model.id.trim_start_matches("whisper-") == wanted)
}

pub fn selected_whisper_model(raw: Option<&str>) -> &'static WhisperModel {
    raw.and_then(whisper_model)
        .or_else(|| whisper_model(DEFAULT_WHISPER_MODEL))
        .unwrap_or(&WHISPER_MODELS[0])
}

pub fn whisper_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("engines").join("whisper")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_pinned_to_a_revision_and_a_digest() {
        for model in WHISPER_MODELS {
            assert_eq!(model.sha256.len(), 64);
            assert!(model.url().contains(WHISPER_REVISION));
            assert!(model.url().ends_with(model.file));
        }
    }

    #[test]
    fn selection_accepts_short_names_and_falls_back_to_base() {
        assert_eq!(selected_whisper_model(Some("small")).id, "whisper-small");
        assert_eq!(
            selected_whisper_model(Some("WHISPER-TINY")).id,
            "whisper-tiny"
        );
        assert_eq!(selected_whisper_model(Some("huge")).id, "whisper-base");
        assert_eq!(selected_whisper_model(None).id, "whisper-base");
        assert_eq!(
            whisper_dir(Path::new("/data")),
            PathBuf::from("/data/engines/whisper")
        );
    }
}
