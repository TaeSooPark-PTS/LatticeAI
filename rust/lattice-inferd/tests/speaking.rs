//! Reads text aloud with the real voice, listens to it again and takes it back.
//! `LATTICE_SPEECH_MODELS` names a folder that holds `supertonic-3-int8/`,
//! `moonshine-tiny-en/` and `silero-vad-6.3-16k/`. With `LATTICE_SPEECH_OUTPUT` the sound is
//! kept there as WAV files.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_inferd::asr::{Moonshine, Recognizer};
use lattice_inferd::audio::{frame_samples, resample, write_wav, AudioEpoch};
use lattice_inferd::models::{known, InstalledModel, SpeechModelKind, VAD_FILE};
use lattice_inferd::tts::{
    language_of, sentences, Disclosure, Narrator, PublicationGate, Supertonic, Synthesizer, Voice,
};
use lattice_inferd::vad::{SileroDetector, SpeechDetector, SILERO_WINDOW};

static WRITING: Mutex<()> = Mutex::new(());

fn model(name: &str, kind: SpeechModelKind) -> InstalledModel {
    let folder = std::env::var("LATTICE_SPEECH_MODELS").expect("LATTICE_SPEECH_MODELS is not set");
    let dir = PathBuf::from(folder).join(name);
    let manifest = serde_json::to_vec(&known(name).expect("known").manifest()).expect("manifest");
    let written = WRITING.lock().expect("lock");
    std::fs::write(dir.join("manifest.json"), manifest).expect("write");
    let model = InstalledModel::open(&dir, kind).expect("model");
    drop(written);
    model
}

fn supertonic() -> Supertonic {
    let model = model("supertonic-3-int8", SpeechModelKind::Synthesis);
    Supertonic::open(&model, 0).expect("voice")
}

struct Open;

impl PublicationGate for Open {
    fn publish(&self, publish: &mut dyn FnMut()) -> Result<(), String> {
        publish();
        Ok(())
    }
}

fn speak(voice: &mut Supertonic, name: &str, text: &str) -> Vec<f32> {
    let begun = Instant::now();
    let sound = voice
        .synthesize(text, language_of(text, "en"), &|| false)
        .expect("speech")
        .expect("not cancelled");
    println!(
        "{name}: {:.2} s of speech in {:.2} s",
        sound.len() as f32 / voice.rate() as f32,
        begun.elapsed().as_secs_f32()
    );
    if let Ok(folder) = std::env::var("LATTICE_SPEECH_OUTPUT") {
        let samples: Vec<i16> = sound
            .iter()
            .map(|sample| (sample * 32_767.0) as i16)
            .collect();
        let path = PathBuf::from(folder).join(format!("{name}.wav"));
        std::fs::write(path, write_wav(voice.rate(), &samples)).expect("write");
    }
    resample(&sound, voice.rate(), 16_000)
}

#[test]
#[ignore = "needs the speech models; run with --nocapture"]
fn what_is_read_aloud_can_be_understood_again() {
    let mut voice = supertonic();
    let english = speak(
        &mut voice,
        "english",
        "The meeting starts at nine tomorrow morning in the small room.",
    );
    let model = model("moonshine-tiny-en", SpeechModelKind::Recognition);
    let heard = Moonshine::open(&model)
        .expect("recognizer")
        .transcribe(&english)
        .expect("text");
    println!("heard again: {heard}");
    let heard = heard.to_lowercase().replace('-', "");
    for word in ["meeting", "tomorrow", "morning", "small", "room"] {
        assert!(heard.contains(word), "{word}");
    }
    let korean = speak(
        &mut voice,
        "korean",
        "내일 아침 아홉 시에 작은 회의실에서 회의를 시작합니다.",
    );
    assert!((2.0..9.0).contains(&(korean.len() as f32 / 16_000.0)));
    assert!(speech_share(&korean) > 0.6);
    assert!(voice.synthesize("hi", "xx", &|| false).is_err());
    assert!(voice
        .synthesize("hello there", "en", &|| true)
        .expect("cancelled")
        .is_none());
}

/// The share of the sound that the voice activity model takes for speech.
fn speech_share(sound: &[f32]) -> f32 {
    let model = model("silero-vad-6.3-16k", SpeechModelKind::VoiceActivity);
    let mut detector = SileroDetector::open(&model.read(VAD_FILE).expect("file")).expect("vad");
    let windows = sound.as_chunks::<SILERO_WINDOW>().0;
    let count = windows.len();
    let speech = windows
        .iter()
        .filter(|window| {
            detector
                .probability(window.as_slice())
                .expect("probability")
                > 0.5
        })
        .count();
    println!("{speech} of {count} windows are speech");
    speech as f32 / count as f32
}

#[test]
#[ignore = "needs the speech models; run with --nocapture"]
fn an_answer_stops_within_80_ms_of_a_revocation() {
    const RATE: u32 = 48_000;
    let (mut narrator, mut player) =
        Narrator::start(Box::new(supertonic()), AudioEpoch::new(), RATE).expect("narrator");
    let answer =
        "첫 번째 문장을 읽습니다. 두 번째 문장은 조금 더 길게 읽어 봅니다. 마지막 문장입니다.";
    let begun = Instant::now();
    for (index, text) in sentences(answer).into_iter().enumerate() {
        narrator
            .say(Voice {
                id: index.to_string(),
                language: language_of(&text, "en").into(),
                text,
                gate: Arc::new(Open),
            })
            .expect("say");
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let device = std::thread::spawn(move || {
        let mut out = vec![0_i16; frame_samples(RATE)];
        let begun = Instant::now();
        let mut last = None;
        let mut first = None;
        for tick in 1..=600_u32 {
            let due = Duration::from_millis(10) * tick;
            std::thread::sleep(due.saturating_sub(begun.elapsed()));
            player.fill(&mut out);
            if let Some(place) = out.iter().rposition(|sample| sample.abs() > 8) {
                let ends = Duration::from_secs_f64((place + 1) as f64 / f64::from(RATE));
                last = Some(begun + due + Duration::from_millis(10) + ends);
                if first.is_none() {
                    first = Some(begun.elapsed());
                    sender.send(()).expect("send");
                }
            } else if first.is_some() && last.is_some_and(|last| last.elapsed().as_millis() > 1_500)
            {
                break;
            }
        }
        last
    });
    receiver.recv().expect("first sound");
    println!("first sound after {:.2} s", begun.elapsed().as_secs_f32());
    std::thread::sleep(Duration::from_millis(1_500));
    let revoked = Instant::now();
    let report = narrator.revoke("scope_revoked");
    let silent = device.join().expect("device").expect("sound");
    let delay = silent.saturating_duration_since(revoked);
    println!("last sound {delay:?} after the revocation, {report:?}");
    assert!(delay < Duration::from_millis(80));
    let states: Vec<Disclosure> = report
        .receipts
        .iter()
        .map(|receipt| receipt.disclosure)
        .collect();
    assert_eq!(states.first(), Some(&Disclosure::DisclosedIrrevocable));
    assert_eq!(states.last(), Some(&Disclosure::Withheld));
}
