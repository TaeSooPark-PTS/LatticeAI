//! Measures how long the voice goes on after a person starts to talk, in real time and with
//! recorded speech. The sound card is simulated: a 10 ms buffer in each direction.
//!
//! `LATTICE_SPEECH_MODELS` names a folder that holds `silero-vad-6.3-16k/` with its manifest,
//! and `LATTICE_SPEECH_SAMPLES` one with WAV recordings of speech.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lattice_inferd::audio::{frame_samples, pcm_ring, read_wav, resample, Player, SPEECH_FRAME};
use lattice_inferd::barge::{BargeConfig, BargeIn, EchoControl, Interrupter, Listener};
use lattice_inferd::models::{InstalledModel, SpeechModelKind, VAD_FILE};
use lattice_inferd::vad::SileroDetector;

const TICK: Duration = Duration::from_millis(10);
const RATE: u32 = 48_000;
/// Sound before the speech, so that the detector knows the room.
const LEAD_TICKS: usize = 40;
/// Ticks in ten seconds of room sounds for which the voice may be held in doubt.
const MOST_HELD: usize = 50;

fn folder(variable: &str) -> PathBuf {
    PathBuf::from(std::env::var(variable).unwrap_or_else(|_| panic!("{variable} is not set")))
}

fn level(frame: &[f32]) -> f32 {
    let power: f32 = frame.iter().map(|sample| sample * sample).sum();
    10.0 * (power / frame.len() as f32 + 1e-10).log10()
}

/// The frames where speech starts after a quarter of a second of quiet.
fn onsets(speech: &[f32]) -> Vec<usize> {
    let levels: Vec<f32> = speech
        .as_chunks::<SPEECH_FRAME>()
        .0
        .iter()
        .map(|frame| level(frame))
        .collect();
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let peak = sorted[sorted.len() * 95 / 100];
    let mut quiet = 0;
    let mut found = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        if *level <= peak - 30.0 {
            quiet += 1;
            continue;
        }
        let ahead = &levels[index..(index + 15).min(levels.len())];
        let steady = ahead.iter().filter(|level| **level > peak - 30.0).count();
        let loud = ahead.iter().take(10).any(|level| *level > peak - 15.0);
        if quiet >= 25 && steady >= 11 && loud {
            found.push(index * SPEECH_FRAME);
        }
        quiet = 0;
    }
    found
}

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Plays a long answer while `microphone` is heard. Returns how long after `starts` samples the
/// last audible sample left the simulated speaker. A pause that the answer goes on from does
/// not count.
fn trial(model: &[u8], config: BargeConfig, microphone: &[i16], starts: usize) -> Option<f64> {
    let interrupter = Interrupter::default();
    let barge = BargeIn::new(config, EchoControl::System, interrupter.clone(), || {
        Ok(Box::new(SileroDetector::open(model)?))
    })
    .expect("listener");
    let (_listener, mut capture) = Listener::start(barge, |_| {}).expect("thread");
    let (mut writer, reader) = pcm_ring(50, frame_samples(RATE));
    let mut player = Player::new(reader, interrupter.audio.clone(), RATE);
    let answer = vec![6_000_i16; frame_samples(RATE)];
    let mut out = vec![0_i16; frame_samples(RATE)];
    let begun = Instant::now();
    let mut silent_from = None;
    for (tick, frame) in microphone.as_chunks::<SPEECH_FRAME>().0.iter().enumerate() {
        while writer.push(0, 1, &answer).is_ok() {}
        let due = TICK * (tick as u32 + 1);
        std::thread::sleep(due.saturating_sub(begun.elapsed()));
        player.fill(&mut out);
        capture.accept(frame);
        let audible = out.iter().rposition(|sample| *sample != 0);
        if audible == Some(out.len() - 1) {
            silent_from = None;
        } else if silent_from.is_none() {
            let buffer_starts = due + TICK;
            let samples = audible.map_or(0, |last| last + 1);
            silent_from = Some(buffer_starts.as_secs_f64() + samples as f64 / f64::from(RATE));
        }
        if interrupter.audio.current() > 0 {
            break;
        }
    }
    silent_from
        .filter(|_| interrupter.audio.current() > 0)
        .map(|silent| (silent - starts as f64 / 16_000.0) * 1_000.0)
}

fn percentile(sorted: &[f64], percent: usize) -> f64 {
    sorted[(sorted.len() * percent).div_ceil(100).max(1) - 1]
}

fn silero() -> Vec<u8> {
    InstalledModel::open(
        &folder("LATTICE_SPEECH_MODELS").join("silero-vad-6.3-16k"),
        SpeechModelKind::VoiceActivity,
    )
    .and_then(|model| model.read(VAD_FILE))
    .expect("model")
}

/// Room sounds that are not speech, each for ten seconds.
fn room_sounds() -> Vec<(&'static str, Vec<f32>)> {
    let mut noise = Noise(11);
    let mut hum = 0.0_f32;
    let seconds = |at: usize| at as f32 / 16_000.0;
    let mut sound = |make: &mut dyn FnMut(usize, f32) -> f32| -> Vec<f32> {
        (0..160_000).map(|at| make(at, noise.next())).collect()
    };
    vec![
        ("silence", sound(&mut |_, _| 0.0)),
        ("hiss", sound(&mut |_, noise| noise * 0.05)),
        (
            "fan",
            sound(&mut |_, noise| {
                hum = hum * 0.98 + noise * 0.02;
                hum
            }),
        ),
        (
            "typing",
            sound(&mut |at, noise| {
                let since = (at % 2_400) as f32;
                noise * 0.5 * (-since / 40.0).exp()
            }),
        ),
        (
            "mains",
            sound(&mut |at, _| (std::f32::consts::TAU * 60.0 * seconds(at)).sin() * 0.1),
        ),
        (
            "beeps",
            sound(&mut |at, _| {
                let on = f32::from(at % 16_000 < 3_200);
                on * (std::f32::consts::TAU * 1_000.0 * seconds(at)).sin() * 0.3
            }),
        ),
    ]
}

#[test]
#[ignore = "needs the voice activity model; run with --nocapture"]
fn room_sounds_do_not_interrupt() {
    let model = silero();
    let mut fired = Vec::new();
    for (name, sound) in room_sounds() {
        let interrupter = Interrupter::default();
        let mut barge = BargeIn::new(
            BargeConfig::default(),
            EchoControl::System,
            interrupter.clone(),
            || Ok(Box::new(SileroDetector::open(&model)?)),
        )
        .expect("listener");
        let mut held = 0;
        for frame in sound.as_chunks::<SPEECH_FRAME>().0 {
            let frame: Vec<i16> = frame
                .iter()
                .map(|sample| (sample * 32_767.0) as i16)
                .collect();
            barge.accept(&frame).expect("accept");
            held += usize::from(interrupter.audio.paused());
        }
        println!(
            "{name}: {} interruptions in 10 s, held for {} ms",
            interrupter.audio.current(),
            held * 10
        );
        if interrupter.audio.current() > 0 || held > MOST_HELD {
            fired.push(name);
        }
    }
    assert!(fired.is_empty(), "{fired:?}");
}

#[test]
#[ignore = "needs the voice activity model and speech recordings; run with --nocapture"]
fn the_voice_stops_within_80_ms_of_speech() {
    let model = silero();
    let config = BargeConfig::default();
    let mut noise = Noise(7);
    let mut delays = Vec::new();
    let mut missed = 0;
    let mut early = 0;
    for entry in std::fs::read_dir(folder("LATTICE_SPEECH_SAMPLES")).expect("samples") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|extension| extension != "wav") {
            continue;
        }
        let recording = read_wav(&std::fs::read(&path).expect("file")).expect("wav");
        let speech = resample(&recording.samples, recording.rate, 16_000);
        for (index, onset) in onsets(&speech).into_iter().enumerate() {
            for phase in 0..4 {
                let starts = LEAD_TICKS * SPEECH_FRAME + phase * 128 + index % 128;
                let end = (onset + 6_400).min(speech.len());
                let bed = if phase % 2 == 0 { 0.0017 } else { 0.0098 };
                let microphone: Vec<i16> = std::iter::repeat_n(0.0, starts)
                    .chain(speech[onset..end].iter().copied())
                    .map(|sample| ((sample + bed * noise.next()) * 32_767.0) as i16)
                    .collect();
                match trial(&model, config, &microphone, starts) {
                    Some(delay) if delay < 0.0 => early += 1,
                    Some(delay) => delays.push(delay),
                    None => missed += 1,
                }
            }
        }
    }
    delays.sort_by(f64::total_cmp);
    if let Ok(path) = std::env::var("LATTICE_SPEECH_DELAYS") {
        std::fs::write(path, format!("{delays:?}")).expect("delays");
    }
    println!(
        "{} trials, {missed} missed, {early} early: p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms",
        delays.len() + missed + early,
        percentile(&delays, 50),
        percentile(&delays, 95),
        percentile(&delays, 100),
    );
    assert_eq!((missed, early), (0, 0));
    assert!(percentile(&delays, 95) < 80.0);
}
