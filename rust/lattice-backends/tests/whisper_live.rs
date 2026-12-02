use std::path::PathBuf;

use lattice_backends::speech::{selected_whisper_model, WhisperTranscriber};
use lattice_harness_api::engine::EngineState;
use lattice_harness_api::perception::{Transcriber, TranscriptionRequest};

fn fixture_dir() -> Option<PathBuf> {
    std::env::var_os("LATTICEAI_WHISPER_TEST_DIR").map(PathBuf::from)
}

#[tokio::test]
async fn whisper_transcribes_real_speech_when_a_model_is_installed() {
    let Some(dir) = fixture_dir() else {
        eprintln!("LATTICEAI_WHISPER_TEST_DIR unset; live whisper check skipped");
        return;
    };
    let transcriber = WhisperTranscriber::new(selected_whisper_model(Some("tiny")), &dir);
    let engine = transcriber.engine();
    let on = engine.on().await.expect("whisper on");
    assert_eq!(on.state, EngineState::Loaded);
    assert!(on.resident_bytes() > 0);
    for name in ["jfk.wav", "jfk48.wav", "jfk44.m4a"] {
        let audio = std::fs::read(dir.join(name)).expect("audio fixture");
        let transcript = transcriber
            .transcribe(TranscriptionRequest {
                audio,
                filename: Some(name.to_string()),
                mime: None,
                language: Some("en".into()),
            })
            .await
            .expect("transcribe");
        eprintln!("{name}: {}", transcript.text);
        let lowered = transcript.text.to_ascii_lowercase();
        assert!(
            lowered.contains("ask not what your country can do for you"),
            "{name}: {}",
            transcript.text
        );
        assert!((10_000..12_000).contains(&transcript.duration_ms));
        assert!(!transcript.segments.is_empty());
    }
    let off = engine.off().await.expect("whisper off");
    assert_eq!(off.state, EngineState::Unloaded);
    assert_eq!(off.resident_bytes(), 0);
}
