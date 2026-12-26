use std::path::PathBuf;

use lattice_harness_api::{HarnessError, HarnessResult};

use super::wire::HeardModel;
use crate::asr::{Moonshine, Recognizer, Whisper, WEIGHTS_FILE};
use crate::models::{known, plain_name, InstalledModel, SpeechModelKind, KNOWN, VAD_FILE};
use crate::tasks::{Loaded, Task};
use crate::tts::{Supertonic, Synthesizer};
use crate::vad::{LevelDetector, SileroDetector, SpeechDetector};

/// Names the detector that only measures loudness. It needs no model, and is meant for people who
/// hold a key while they talk.
pub const LEVEL_DETECTOR: &str = "level";
const LEVEL_WINDOW: usize = 512;
const LEVEL_DECIBELS: f32 = 40.0;

/// Opens models by their names.
pub trait SpeechEngines: Send + Sync {
    fn models(&self) -> Vec<HeardModel>;
    /// One detector for each lane, from one reading of the model.
    fn detectors(&self, model: &str, count: usize) -> HarnessResult<Vec<Box<dyn SpeechDetector>>>;
    /// `language` names the spoken language when it is known.
    fn recognizer(&self, model: &str, language: Option<&str>)
        -> HarnessResult<Box<dyn Recognizer>>;
    fn synthesizer(&self, model: &str, voice: usize) -> HarnessResult<Box<dyn Synthesizer>>;
    /// Opens the model that does a task for packs.
    fn task(&self, task: &Task) -> HarnessResult<Loaded> {
        Err(HarnessError::unsupported(format!(
            "the model for {}",
            task.name
        )))
    }
}

/// The models in one folder, each in a folder of its own name.
#[derive(Debug, Clone)]
pub struct InstalledEngines {
    root: PathBuf,
}

impl InstalledEngines {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn open(&self, name: &str, kind: SpeechModelKind) -> HarnessResult<InstalledModel> {
        if !plain_name(name) {
            return Err(HarnessError::invalid("this is not the name of a model"));
        }
        let model = InstalledModel::open(&self.root.join(name), kind)?;
        if model.name() != name {
            return Err(HarnessError::invalid(format!(
                "the folder {name} holds another model"
            )));
        }
        Ok(model)
    }
}

impl SpeechEngines for InstalledEngines {
    fn models(&self) -> Vec<HeardModel> {
        KNOWN
            .iter()
            .map(|model| HeardModel {
                name: model.name.into(),
                title: model.title.into(),
                kind: model.kind,
                license: model.license.into(),
                source: model.source.into(),
                languages: model.languages.iter().map(|&code| code.into()).collect(),
                notice: model.notice.map(str::to_owned),
                installed: self.open(model.name, model.kind).is_ok(),
            })
            .collect()
    }

    fn detectors(&self, model: &str, count: usize) -> HarnessResult<Vec<Box<dyn SpeechDetector>>> {
        if model == LEVEL_DETECTOR {
            let level = LevelDetector::new(LEVEL_WINDOW, LEVEL_DECIBELS);
            return Ok((0..count)
                .map(|_| Box::new(level.clone()) as Box<dyn SpeechDetector>)
                .collect());
        }
        let bytes = self
            .open(model, SpeechModelKind::VoiceActivity)?
            .read(VAD_FILE)?;
        (0..count)
            .map(|_| Ok(Box::new(SileroDetector::open(&bytes)?) as Box<dyn SpeechDetector>))
            .collect()
    }

    fn recognizer(
        &self,
        model: &str,
        language: Option<&str>,
    ) -> HarnessResult<Box<dyn Recognizer>> {
        let model = self.open(model, SpeechModelKind::Recognition)?;
        if model.has(WEIGHTS_FILE) {
            return Ok(Box::new(Whisper::open(&model, language)?));
        }
        Ok(Box::new(Moonshine::open(&model)?))
    }

    fn synthesizer(&self, model: &str, voice: usize) -> HarnessResult<Box<dyn Synthesizer>> {
        let model = self.open(model, SpeechModelKind::Synthesis)?;
        Ok(Box::new(Supertonic::open(&model, voice)?))
    }

    fn task(&self, task: &Task) -> HarnessResult<Loaded> {
        let kind = known(task.model).map_or(SpeechModelKind::Pack, |model| model.kind);
        Loaded::open(&self.open(task.model, kind)?, task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_in_the_folder_are_opened() {
        let root = tempfile::tempdir().expect("folder");
        let engines = InstalledEngines::new(root.path().to_path_buf());
        for name in ["../secret", "", "/etc", "a/b"] {
            let error = engines
                .recognizer(name, None)
                .err()
                .expect("refused")
                .to_string();
            assert!(error.contains("not the name"), "{error}");
        }
        assert!(engines.recognizer("moonshine-tiny-en", None).is_err());
        assert_eq!(
            engines.detectors(LEVEL_DETECTOR, 2).expect("level").len(),
            2
        );
        assert!(engines.detectors("silero-vad-6.3-16k", 1).is_err());
        let models = engines.models();
        assert_eq!(models.len(), KNOWN.len());
        assert!(models.iter().all(|model| !model.installed));
    }
}
