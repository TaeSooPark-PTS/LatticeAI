use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::resource::engines::{EmbeddedSlot, Loaded};
use lattice_harness_api::engine::{Engine, EngineId};
use lattice_harness_api::perception::{
    Transcriber, Transcript, TranscriptSegment, TranscriptionRequest,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::catalog::WhisperModel;
use super::decode::{decode_to_mono_16k, extension_of, SUPPORTED_AUDIO_EXTENSIONS};
use crate::assets::{installed_with_size, verify_sha256};

const PROVIDER: &str = "whisper-rs";

pub struct WhisperTranscriber {
    model: &'static WhisperModel,
    path: PathBuf,
    slot: Arc<EmbeddedSlot<WhisperContext>>,
    threads: i32,
}

fn backend_error(detail: impl std::fmt::Display) -> HarnessError {
    HarnessError::backend(PROVIDER, detail.to_string(), false)
}

fn load_context(
    path: &Path,
    model: &'static WhisperModel,
) -> HarnessResult<Loaded<WhisperContext>> {
    if let Some(reason) = installed_with_size(path, model.bytes) {
        return Err(HarnessError::not_found(reason));
    }
    verify_sha256(path, model.sha256)?;
    let path_text = path
        .to_str()
        .ok_or_else(|| HarnessError::invalid("whisper model path is not UTF-8"))?;
    let context = WhisperContext::new_with_params(path_text, WhisperContextParameters::default())
        .map_err(backend_error)?;
    Ok(Loaded {
        value: Arc::new(context),
        bytes: model.resident_estimate(),
        model_id: Some(model.id.to_string()),
    })
}

fn default_threads() -> i32 {
    std::thread::available_parallelism()
        .map(|count| i32::try_from(count.get().clamp(1, 8)).unwrap_or(4))
        .unwrap_or(4)
}

fn language_code(raw: Option<&str>) -> Option<String> {
    let code = raw?.trim().to_ascii_lowercase();
    let code = code.split(['-', '_']).next().unwrap_or("").to_string();
    (code.len() == 2 && code.chars().all(|c| c.is_ascii_lowercase())).then_some(code)
}

impl WhisperTranscriber {
    pub fn new(model: &'static WhisperModel, dir: &Path) -> Self {
        let path = model.path_in(dir);
        let load_path = path.clone();
        let probe_path = path.clone();
        let slot = EmbeddedSlot::new(
            EngineId::Whisper,
            Arc::new(move || {
                let path = load_path.clone();
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || load_context(&path, model))
                        .await
                        .map_err(|error| HarnessError::internal(error.to_string()))?
                })
            }),
        )
        .with_availability(Arc::new(move || {
            installed_with_size(&probe_path, model.bytes)
        }));
        Self {
            model,
            path,
            slot: Arc::new(slot),
            threads: default_threads(),
        }
    }

    pub fn model(&self) -> &'static WhisperModel {
        self.model
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn engine(&self) -> Arc<dyn Engine> {
        Arc::clone(&self.slot) as Arc<dyn Engine>
    }

    pub fn slot(&self) -> Arc<EmbeddedSlot<WhisperContext>> {
        Arc::clone(&self.slot)
    }

    pub fn installed(&self) -> bool {
        installed_with_size(&self.path, self.model.bytes).is_none()
    }

    async fn run(&self, request: TranscriptionRequest) -> HarnessResult<Transcript> {
        let extension = extension_of(request.filename.as_deref(), request.mime.as_deref());
        if let Some(ext) = extension.as_deref() {
            if !SUPPORTED_AUDIO_EXTENSIONS.contains(&ext) {
                return Err(HarnessError::invalid(format!(
                    "'.{ext}' is not a supported audio container. Supported: {}",
                    SUPPORTED_AUDIO_EXTENSIONS.join(", ")
                )));
            }
        }
        let context = self.slot.acquire().await?;
        let threads = self.threads;
        let language = language_code(request.language.as_deref());
        let model_id = self.model.id.to_string();
        tokio::task::spawn_blocking(move || {
            let audio = decode_to_mono_16k(&request.audio, extension.as_deref())?;
            let mut state = context.create_state().map_err(backend_error)?;
            let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
            params.set_n_threads(threads);
            params.set_translate(false);
            params.set_language(Some(language.as_deref().unwrap_or("auto")));
            params.set_print_special(false);
            params.set_print_progress(false);
            params.set_print_realtime(false);
            params.set_print_timestamps(false);
            params.set_suppress_blank(true);
            state.full(params, &audio.samples).map_err(backend_error)?;
            let mut segments = Vec::new();
            for segment in state.as_iter() {
                let text = segment
                    .to_str_lossy()
                    .map_err(backend_error)?
                    .trim()
                    .to_string();
                if text.is_empty() {
                    continue;
                }
                segments.push(TranscriptSegment {
                    start_ms: u64::try_from(segment.start_timestamp()).unwrap_or(0) * 10,
                    end_ms: u64::try_from(segment.end_timestamp()).unwrap_or(0) * 10,
                    text,
                });
            }
            let detected =
                whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(str::to_string);
            let text = segments
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            Ok(Transcript {
                text,
                segments,
                language: language.or(detected),
                model_id,
                provider: PROVIDER.to_string(),
                duration_ms: audio.duration_ms,
            })
        })
        .await
        .map_err(|error| HarnessError::internal(error.to_string()))?
    }
}

impl Transcriber for WhisperTranscriber {
    fn model_id(&self) -> String {
        self.model.id.to_string()
    }

    fn provider(&self) -> String {
        PROVIDER.to_string()
    }

    fn transcribe(
        &self,
        request: TranscriptionRequest,
    ) -> BoxFuture<'_, HarnessResult<Transcript>> {
        Box::pin(self.run(request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::catalog::selected_whisper_model;
    use lattice_harness_api::engine::EngineState;

    #[test]
    fn language_codes_are_normalised() {
        assert_eq!(language_code(Some("ko-KR")).as_deref(), Some("ko"));
        assert_eq!(language_code(Some("EN")).as_deref(), Some("en"));
        assert_eq!(language_code(Some("auto")), None);
        assert_eq!(language_code(None), None);
    }

    #[tokio::test]
    async fn a_missing_model_is_unavailable_and_transcription_refuses() {
        let dir = tempfile::tempdir().expect("dir");
        let transcriber = WhisperTranscriber::new(selected_whisper_model(Some("tiny")), dir.path());
        assert!(!transcriber.installed());
        let status = transcriber.engine().status().await;
        assert_eq!(status.state, EngineState::Unavailable);
        assert!(status.detail.unwrap_or_default().contains("not installed"));
        assert!(transcriber.engine().on().await.is_err());
        let refused = transcriber
            .transcribe(TranscriptionRequest {
                audio: vec![0; 16],
                filename: Some("memo.wav".into()),
                mime: None,
                language: None,
            })
            .await
            .expect_err("engine is off");
        assert!(refused.to_string().contains("off"));
        let unsupported = transcriber
            .transcribe(TranscriptionRequest {
                audio: vec![0; 16],
                filename: Some("memo.exe".into()),
                mime: None,
                language: None,
            })
            .await
            .expect_err("unsupported");
        assert!(unsupported
            .to_string()
            .contains("not a supported audio container"));
    }

    #[tokio::test]
    async fn a_corrupt_model_fails_its_digest_before_loading() {
        let dir = tempfile::tempdir().expect("dir");
        let model = selected_whisper_model(Some("tiny"));
        let path = model.path_in(dir.path());
        let file = std::fs::File::create(&path).expect("create");
        file.set_len(model.bytes).expect("size");
        let transcriber = WhisperTranscriber::new(model, dir.path());
        assert!(transcriber.installed());
        let error = transcriber.engine().on().await.expect_err("digest");
        assert!(error.to_string().contains("SHA-256"));
        assert_eq!(
            transcriber.engine().status().await.state,
            EngineState::Failed
        );
    }
}
