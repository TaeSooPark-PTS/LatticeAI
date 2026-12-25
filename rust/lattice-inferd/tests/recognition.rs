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

fn letters(text: &str) -> Vec<char> {
    text.to_lowercase()
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .collect()
}

fn mistakes(wanted: &[char], heard: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=heard.len()).collect();
    for (at, letter) in wanted.iter().enumerate() {
        let mut corner = row[0];
        row[0] = at + 1;
        for (place, other) in heard.iter().enumerate() {
            let above = row[place + 1];
            row[place + 1] = (above + 1)
                .min(row[place] + 1)
                .min(corner + usize::from(letter != other));
            corner = above;
        }
    }
    row[heard.len()]
}

/// `LATTICE_SPEECH_SAMPLES` holds recordings of people and `test.tsv` of the public FLEURS
/// collection, whose second column is a file and whose fourth column is what was said.
/// With `LATTICE_SPEECH_COMMANDS` it holds short commands to the application in the same form.
#[test]
#[ignore = "needs a Whisper model and the Korean part of FLEURS; run with --release --nocapture"]
fn recorded_korean_people_are_recognised() {
    let samples = folder("LATTICE_SPEECH_SAMPLES");
    let list = std::fs::read_to_string(samples.join("test.tsv")).expect("list");
    let commands = std::env::var("LATTICE_SPEECH_COMMANDS").is_ok();
    let small = if commands { 0.2 } else { 0.12 };
    for (name, most) in [("whisper-base", 0.2), ("whisper-small", small)] {
        let dir = folder("LATTICE_SPEECH_MODELS").join(name);
        let model = InstalledModel::open(&dir, SpeechModelKind::Recognition).expect("model");
        let mut recognizer = Whisper::open(&model, Some("ko")).expect("session");
        recognizer.expect_commands(commands);
        let (mut wrong, mut all, mut spoken, mut took) = (0, 0, 0.0, 0.0);
        for line in list.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            if !samples.join(fields[1]).is_file() {
                continue;
            }
            let sound = speech(fields[1]);
            let begun = Instant::now();
            let heard = recognizer.transcribe(&sound).expect("transcribe");
            took += begun.elapsed().as_secs_f64();
            spoken += sound.len() as f64 / 16_000.0;
            let wanted = letters(fields[3]);
            wrong += mistakes(&wanted, &letters(&heard));
            all += wanted.len();
        }
        let rate = wrong as f64 / all as f64;
        println!("{name}: {all} letters, {rate:.4} wrong, {spoken:.0} s in {took:.0} s");
        assert!(rate <= most, "{name}: {rate}");
    }
}
