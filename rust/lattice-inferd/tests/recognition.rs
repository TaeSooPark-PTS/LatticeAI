//! Recognises recorded English speech. `LATTICE_SPEECH_MODELS` names a folder that holds
//! `moonshine-tiny-en/`, and `LATTICE_SPEECH_SAMPLES` one with `beckett.wav`.

use std::path::PathBuf;
use std::time::Instant;

use lattice_inferd::asr::{
    Moonshine, Recognizer, StreamConfig, StreamingRecognizer, TranscriptEvent, Whisper,
};
use lattice_inferd::audio::{read_wav, resample};
use lattice_inferd::models::{InstalledModel, SpeechModelKind};

const SPOKEN: &str = "ever tried ever failed no matter try again fail again fail better";

fn folder(variable: &str) -> PathBuf {
    PathBuf::from(std::env::var(variable).unwrap_or_else(|_| panic!("{variable} is not set")))
}

fn moonshine() -> Moonshine {
    let dir = folder("LATTICE_SPEECH_MODELS").join("moonshine-tiny-en");
    let model = InstalledModel::open(&dir, SpeechModelKind::Recognition).expect("model");
    Moonshine::open(&model).expect("session")
}

fn speech(name: &str) -> Vec<f32> {
    let path = folder("LATTICE_SPEECH_SAMPLES").join(name);
    let recording = read_wav(&std::fs::read(path).expect("file")).expect("wav");
    resample(&recording.samples, recording.rate, 16_000)
}

fn plain(text: &str) -> String {
    text.to_lowercase()
        .split(|letter: char| !letter.is_alphanumeric() && letter != '\'')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
#[ignore = "needs the recognition model and speech recordings; run with --nocapture"]
fn recorded_speech_is_recognised_in_one_pass_and_as_a_stream() {
    let speech = speech("beckett.wav");
    let mut recognizer = moonshine();
    let begun = Instant::now();
    let whole = recognizer.transcribe(&speech).expect("transcribe");
    println!(
        "{:.1} s of speech in {:.2} s: {whole}",
        speech.len() as f32 / 16_000.0,
        begun.elapsed().as_secs_f32()
    );
    assert_eq!(plain(&whole), SPOKEN);
    let mut stream = StreamingRecognizer::new(Box::new(recognizer), StreamConfig::default());
    stream.begin(0);
    let samples: Vec<i16> = speech
        .iter()
        .map(|sample| (sample * 32_767.0) as i16)
        .collect();
    let mut stable = String::new();
    let mut slowest = 0.0_f32;
    for piece in samples.chunks(1_600) {
        stream.push(piece);
        let begun = Instant::now();
        for event in stream.advance().expect("advance") {
            if let TranscriptEvent::Partial {
                stable: now,
                tentative,
                ..
            } = event
            {
                println!("{now} | {tentative}");
                assert!(now.starts_with(&stable));
                stable = now;
            }
        }
        slowest = slowest.max(begun.elapsed().as_secs_f32());
    }
    let last = stream.finish().expect("finish");
    println!("slowest pass {slowest:.2} s, final {last:?}");
    assert!(matches!(
        last.as_slice(),
        [TranscriptEvent::Segment { text, .. }] if plain(text) == SPOKEN
    ));
}

const KOREAN: &str = "안녕하세요 오늘 회의는 오후 세 시에 시작합니다";

/// The share of the letters of `wanted` that `heard` holds in the same order.
fn agreement(wanted: &str, heard: &str) -> f32 {
    let letters =
        |text: &str| -> Vec<char> { text.chars().filter(|c| c.is_alphanumeric()).collect() };
    let (wanted, heard) = (letters(wanted), letters(heard));
    let mut best = vec![0_usize; heard.len() + 1];
    for letter in &wanted {
        let mut before = 0;
        for (at, other) in heard.iter().enumerate() {
            let above = best[at + 1];
            best[at + 1] = if letter == other {
                before + 1
            } else {
                above.max(best[at])
            };
            before = above;
        }
    }
    best[heard.len()] as f32 / wanted.len().max(1) as f32
}

#[test]
#[ignore = "needs whisper-base and korean.wav, which `say -v Yuna` can speak; run with --nocapture"]
fn korean_speech_is_recognised() {
    let dir = folder("LATTICE_SPEECH_MODELS").join("whisper-base");
    let model = InstalledModel::open(&dir, SpeechModelKind::Recognition).expect("model");
    let mut recognizer = Whisper::open(&model, Some("ko-KR")).expect("whisper");
    let speech = speech("korean.wav");
    let begun = Instant::now();
    let text = recognizer.transcribe(&speech).expect("text");
    println!("{:.2} s: {text}", begun.elapsed().as_secs_f32());
    assert!(agreement(KOREAN, &text) > 0.8, "{text}");
}
