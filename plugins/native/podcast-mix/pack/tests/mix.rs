//! Mixes of synthetic voices and music, measured.

use std::f64::consts::PI;

use audio_text_edit::pcm::Pcm;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, PackError, PackResult};
use podcast_mix_pack::loudness::{from_db, Meter, RATE};
use podcast_mix_pack::mix::{combine, Options, Role, Setting, Track};
use podcast_mix_pack::PodcastMix;
use serde_json::{json, Value};

struct Chance(u64);

impl Chance {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// Speech-like sound in these seconds, over noise.
fn voice(
    seconds: f64,
    turns: &[(f64, f64)],
    level: f64,
    noise: f64,
    chance: &mut Chance,
) -> Vec<f32> {
    let pitch = 100.0 + chance.next() * 120.0;
    let mut phase = 0.0;
    let mut loud = 1.0;
    (0..(seconds * f64::from(RATE)) as usize)
        .map(|n| {
            let t = n as f64 / f64::from(RATE);
            if n % 12_000 == 0 {
                loud = 0.4 + 0.9 * chance.next();
            }
            phase += 2.0 * PI * pitch * (1.0 + 0.06 * (t * 5.0).sin()) / f64::from(RATE);
            let hiss = (chance.next() - 0.5) * 2.0 * from_db(noise);
            let syllable = (PI * (t * 4.0).fract()).sin().powi(2);
            let speaks = turns.iter().any(|(from, to)| (*from..*to).contains(&t));
            let tone: f64 = (1..=20)
                .map(|h| (phase * f64::from(h)).sin() / f64::from(h))
                .sum();
            let sound = if speaks { tone * syllable * loud } else { 0.0 };
            (sound * from_db(level) + hiss) as f32
        })
        .collect()
}

fn music(seconds: f64, level: f64) -> Vec<f32> {
    (0..(seconds * f64::from(RATE)) as usize)
        .flat_map(|n| {
            let t = n as f64 / f64::from(RATE);
            let chord = |shift: f64| -> f64 {
                [220.0, 277.18, 329.63, 440.0]
                    .iter()
                    .map(|f| (2.0 * PI * f * t + shift).sin())
                    .sum::<f64>()
            };
            [chord(0.0), chord(1.0)].map(|v| (v * 0.25 * from_db(level)) as f32)
        })
        .collect()
}

fn wav(samples: &[f32], channels: u16) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    let mut file = b"RIFF".to_vec();
    file.extend((data.len() as u32 + 36).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend(3_u16.to_le_bytes());
    file.extend(channels.to_le_bytes());
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * u32::from(channels) * 4).to_le_bytes());
    file.extend((channels * 4).to_le_bytes());
    file.extend(32_u16.to_le_bytes());
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

fn bytes_of(content: &Content) -> PackResult<Vec<u8>> {
    match content {
        Content::Inline(bytes) => Ok(bytes.0.clone()),
        Content::File(path) => {
            let bytes = std::fs::read(path);
            drop(std::fs::remove_file(path));
            bytes.map_err(|error| PackError::internal(error.to_string()))
        }
    }
}

#[test]
fn every_mix_meets_its_target() -> PackResult<()> {
    let mut chance = Chance(77);
    let (mut worst, mut highest) = (0.0_f64, f64::NEG_INFINITY);
    for (index, target) in [-16.0, -14.0, -16.0, -23.0, -14.0, -11.0]
        .into_iter()
        .enumerate()
    {
        let first = 8.0 * chance.next() + 3.0;
        let level = |chance: &mut Chance| -30.0 * chance.next() - 6.0;
        let a = voice(
            20.0,
            &[(1.0, first)],
            level(&mut chance),
            -65.0,
            &mut chance,
        );
        let b = voice(
            20.0,
            &[(first, 18.0)],
            level(&mut chance),
            -65.0,
            &mut chance,
        );
        let m = music(20.0, level(&mut chance));
        let host = MemoryHost::for_pack::<PodcastMix>()?
            .file("tracks", "a.wav", "audio/wav", &wav(&a, 1))
            .file("tracks", "b.wav", "audio/wav", &wav(&b, 1))
            .file("tracks", "music.wav", "audio/wav", &wav(&m, 2));
        let outcome = host.run::<PodcastMix>(
            "mix",
            json!({
                "tracks": [{"pan": -0.2}, {"pan": 0.2}, {"role": "music"}],
                "target_lufs": target,
                "true_peak_db": -1.0,
                "format": if index % 2 == 0 { "pcm16" } else { "pcm24" }
            }),
        )?;
        let file = bytes_of(&outcome.files[0].content)?;
        let again = MemoryHost::for_pack::<PodcastMix>()?
            .file("audio", "mix.wav", "audio/wav", &file)
            .run::<PodcastMix>("measure", json!({}))?;
        let (lufs, peak) = (
            number(&again.output["lufs"]),
            number(&again.output["true_peak_db"]),
        );
        eprintln!(
            "target {target}: file {lufs} LUFS, {peak} dBTP, limiter {} dB, {} passes",
            outcome.output["limiter_db"], outcome.output["passes"]
        );
        worst = worst.max((lufs - target).abs());
        highest = highest.max(peak);
    }
    assert!(worst <= 0.5, "{worst}");
    assert!(highest <= -0.99, "{highest}");
    Ok(())
}

fn loudness(samples: &[f32], channels: usize, from: f64, to: f64) -> f64 {
    let place = |t: f64| (t * f64::from(RATE)) as usize * channels;
    let mut meter = Meter::new(channels);
    meter.push(&samples[place(from)..place(to)]);
    meter.finish().integrated.unwrap_or(-120.0)
}

const OPTIONS: Options = Options {
    target_lufs: -16.0,
    true_peak_db: -1.0,
    music_db: -4.0,
    duck_db: 12.0,
};

fn track(host: &MemoryHost, samples: &[f32], channels: usize, role: Role) -> PackResult<Track> {
    let setting = Setting {
        role,
        ..Setting::default()
    };
    Track::prepare(host, Pcm::from_samples(samples, channels, RATE)?, setting)
}

#[test]
fn music_makes_room_for_speech_and_comes_back() -> PackResult<()> {
    let host = MemoryHost::for_pack::<PodcastMix>()?;
    let mut chance = Chance(3);
    let speech = voice(24.0, &[(8.0, 14.0)], -12.0, -70.0, &mut chance);
    let score = music(24.0, -10.0);
    let mut tracks = [
        track(&host, &speech, 1, Role::Voice)?,
        track(&host, &score, 2, Role::Music)?,
    ];
    let both = combine(&host, &mut tracks, OPTIONS)?.to_vec()?;
    let mut alone = [track(&host, &speech, 1, Role::Voice)?];
    let alone = combine(&host, &mut alone, OPTIONS)?.to_vec()?;
    let bed: Vec<f32> = both
        .iter()
        .zip(&alone)
        .map(|(both, voice)| both - voice)
        .collect();
    let before = loudness(&bed, 2, 1.0, 7.0);
    let under = loudness(&bed, 2, 8.0, 14.0);
    let after = loudness(&bed, 2, 17.0, 23.0);
    let speech = loudness(&alone, 2, 8.0, 14.0);
    eprintln!("music {before:.2}, under speech {under:.2}, after {after:.2}, speech {speech:.2}");
    assert!((before - under - 12.0).abs() < 0.5);
    assert!((before - after).abs() < 0.3);
    assert!(speech - under > 14.0);
    Ok(())
}

#[test]
fn voices_become_equal_and_their_noise_goes_down() -> PackResult<()> {
    let host = MemoryHost::for_pack::<PodcastMix>()?;
    let mut chance = Chance(19);
    let mut heard = Vec::new();
    let mut noise = Vec::new();
    for level in [-8.0, -20.0, -32.0] {
        let samples = voice(16.0, &[(1.0, 8.0)], level, level - 42.0, &mut chance);
        let mut tracks = [track(&host, &samples, 1, Role::Voice)?];
        let mixed = combine(&host, &mut tracks, OPTIONS)?.to_vec()?;
        heard.push(loudness(&mixed, 2, 1.0, 8.0));
        let rest = |samples: &[f32], channels: usize| {
            let part = &samples[RATE as usize * 10 * channels..RATE as usize * 15 * channels];
            let power = part.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
            10.0 * (power / part.len() as f64).log10()
        };
        let speech_gain = heard[heard.len() - 1] - loudness(&samples, 1, 1.0, 8.0) - 3.01;
        noise.push(rest(&mixed, 2) - rest(&samples, 1) - speech_gain);
    }
    eprintln!("voices {heard:.2?}, noise relative to speech {noise:.2?} dB");
    let spread = heard.iter().copied().fold(f64::MIN, f64::max)
        - heard.iter().copied().fold(f64::MAX, f64::min);
    assert!(spread < 0.5, "{spread}");
    assert!(noise.iter().all(|change| *change < -10.0));
    Ok(())
}

#[test]
fn silence_is_not_made_loud() -> PackResult<()> {
    let host = MemoryHost::for_pack::<PodcastMix>()?.file(
        "tracks",
        "nothing.wav",
        "audio/wav",
        &wav(&[0.0; 96_000], 1),
    );
    let error = host.run::<PodcastMix>("mix", json!({})).err();
    assert_eq!(error.map(|error| error.code), Some(ErrorCode::InvalidInput));
    Ok(())
}
