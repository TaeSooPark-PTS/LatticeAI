//! Two tiny networks that learned made-up songs, against what the original Open-Unmix code makes of
//! the same song.

use std::error::Error;

use audio_stem_pack::AudioStem;
use audio_text_edit::wav::{SampleFormat, WavWriter};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, OutputFile};
use serde::Deserialize;
use serde_json::json;

type Test = Result<(), Box<dyn Error>>;

const RATE: usize = 44_100;
const VOCALS: &[u8] = include_bytes!("files/vocals.safetensors");
const DRUMS: &[u8] = include_bytes!("files/drums.safetensors");

#[derive(Deserialize)]
struct Expected {
    every: usize,
    parts: std::collections::BTreeMap<String, Vec<Vec<f32>>>,
}

/// The true parts of a song: a voice, drums, and a bass with a chord.
fn parts(key: usize, seconds: usize) -> Vec<Vec<[f32; 2]>> {
    let turn = 2.0 * std::f64::consts::PI;
    let near = |value: f64| ((value * 32_768.0).round_ties_even() / 32_768.0) as f32;
    let mut parts = vec![Vec::new(), Vec::new(), Vec::new()];
    let mut dice = 1_000 + key as u64;
    for at in 0..seconds * RATE {
        let t = at as f64 / RATE as f64;
        let step = (t / 0.5).floor() as usize;
        let note = [0, 4, 7, 5, 2, 9, 4, 0][(step + key) % 8];
        let tone = 262.0 * 2_f64.powf(f64::from(note) / 12.0);
        let voice: f64 = (1..7)
            .map(|part| (turn * tone * f64::from(part) * t).sin() / f64::from(part))
            .sum();
        let voice = 0.3 * voice * (-3.0 * (t % 0.5)).exp();
        dice = (dice * 1_103_515_245 + 12_345) % (1 << 31);
        let noise = dice as f64 / f64::from(1 << 30) - 1.0;
        let drum = 0.3 * noise * (-30.0 * (t % 0.25)).exp();
        let low = 65.4 * 2_f64.powf((key % 5) as f64 / 12.0);
        let bass = 0.2 * (turn * low * t).sin();
        let chord = [196.0, 247.0].map(|tone| (turn * (tone + 7.0 * key as f64) * t).sin());
        let chord = 0.08 * (chord[0] + chord[1]);
        parts[0].push([near(voice * 0.7); 2]);
        parts[1].push([near(drum * 0.8), near(drum * 0.6)]);
        parts[2].push([
            near(bass * 0.7 + chord * 0.9),
            near(bass * 0.7 + chord * 0.3),
        ]);
    }
    parts
}

fn together(parts: &[Vec<[f32; 2]>]) -> Vec<[f32; 2]> {
    (0..parts[0].len())
        .map(|at| [0, 1].map(|channel| parts.iter().map(|part| part[at][channel]).sum()))
        .collect()
}

fn bytes(file: OutputFile) -> Result<Vec<u8>, Box<dyn Error>> {
    Ok(match file.content {
        Content::Inline(bytes) => bytes.0,
        Content::File(path) => {
            let bytes = std::fs::read(&path)?;
            std::fs::remove_file(path)?;
            bytes
        }
    })
}

fn wav(samples: &[[f32; 2]]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut file = WavWriter::create(2, RATE as u32, SampleFormat::Float32)?;
    file.write(samples.as_flattened())?;
    bytes(file.finish("sound.wav")?)
}

fn host(files: &[(&str, &str, &[u8])]) -> Result<MemoryHost, Box<dyn Error>> {
    let mut host = MemoryHost::for_pack::<AudioStem>()?;
    for (slot, name, bytes) in files {
        let kind = match *slot {
            "model" => "application/octet-stream",
            _ => "audio/wav",
        };
        host = host.file(slot, name, kind, bytes);
    }
    Ok(host)
}

#[test]
fn parts_are_those_of_the_original_code() -> Test {
    let expected: Expected = serde_json::from_str(include_str!("files/expected.json"))?;
    let song = wav(&together(&parts(21, 3)))?;
    let host = host(&[
        ("song", "song.wav", &song),
        ("model", "vocals.safetensors", VOCALS),
        ("model", "my drums.safetensors", DRUMS),
    ])?;
    let done = host.run::<AudioStem>("separate", json!({"format": "float32"}))?;
    let names: Vec<_> = done.files.iter().map(|file| file.name.clone()).collect();
    assert_eq!(names, ["vocals.wav", "drums.wav", "rest.wav"]);
    assert_eq!(done.output["duration_ms"], 3_000);
    for file in done.files {
        let expected = &expected.parts[file.name.trim_end_matches(".wav")];
        let samples: Vec<f32> = bytes(file)?[44..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|part| f32::from_le_bytes(*part))
            .collect();
        assert_eq!(samples.len(), 3 * RATE * 2);
        for (channel, wanted) in expected.iter().enumerate() {
            let own = samples.iter().skip(channel).step_by(2);
            for (sample, wanted) in own.step_by(997).zip(wanted) {
                assert!((sample - wanted).abs() < 2e-5, "{sample} {wanted}");
            }
        }
    }
    assert_eq!(expected.every, 997);
    Ok(())
}

#[test]
fn separated_parts_are_nearer_to_the_true_ones_than_the_song_is() -> Test {
    let truth = parts(33, 4);
    let song = wav(&together(&truth))?;
    let files = [
        ("song", "song.wav", &song[..]),
        ("model", "vocals.safetensors", VOCALS),
        ("model", "drums.safetensors", DRUMS),
    ];
    let done = host(&files)?.run::<AudioStem>("separate", json!({}))?;
    let mut sounds = vec![("song", "song.wav".to_string(), song.clone())];
    for (truth, name) in truth.iter().zip(["vocals.wav", "drums.wav", "rest.wav"]) {
        sounds.push(("truth", name.to_string(), wav(truth)?));
    }
    for file in done.files {
        sounds.push(("found", file.name.clone(), bytes(file)?));
    }
    let sounds: Vec<_> = sounds
        .iter()
        .map(|(slot, name, bytes)| (*slot, &name[..], &bytes[..]))
        .collect();
    let told = host(&sounds)?
        .run::<AudioStem>("measure", json!({}))?
        .output;
    assert_eq!(told["seconds"], 4);
    let parts = told["parts"].as_array().ok_or("no parts")?;
    assert_eq!(parts.len(), 3);
    for part in parts {
        let gain = part["sdr_db"].as_f64().zip(part["song_sdr_db"].as_f64());
        let gain = gain.ok_or("no numbers")?;
        assert!(gain.0 > gain.1 + 3.0, "{told}");
    }
    Ok(())
}

#[test]
fn files_that_do_not_fit_are_refused() -> Test {
    let song = wav(&together(&parts(1, 1)))?;
    let run = |files: &[(&str, &str, &[u8])]| -> Result<(ErrorCode, String), Box<dyn Error>> {
        let mut all = vec![("song", "song.wav", &song[..])];
        all.extend(files);
        let answer = host(&all)?.run::<AudioStem>("separate", json!({}));
        let error = answer.err().ok_or("it was accepted")?;
        Ok((error.code, error.message))
    };
    for (files, message) in [
        (
            vec![("model", "model.pth", VOCALS)],
            "does not say its part",
        ),
        (
            vec![("model", "vocals.a", VOCALS), ("model", "vocals.b", DRUMS)],
            "same part",
        ),
        (vec![("model", "bass.pth", &b"nothing"[..])], "safetensors"),
        (vec![("model", "bass.pth", &VOCALS[..9_000])], "cut off"),
        (
            vec![("model", "bass.pth", include_bytes!("files/new.pth"))],
            "not a model that takes songs apart",
        ),
    ] {
        let (code, text) = run(&files)?;
        assert_eq!(code, ErrorCode::InvalidInput);
        assert!(text.contains(message), "{text}");
    }
    Ok(())
}

#[test]
fn stops_when_nobody_waits() -> Test {
    let song = wav(&together(&parts(1, 2)))?;
    let host = host(&[
        ("song", "song.wav", &song),
        ("model", "vocals.safetensors", VOCALS),
    ])?;
    host.cancel();
    let answer = host.run::<AudioStem>("separate", json!({}));
    assert_eq!(
        answer.err().map(|error| error.code),
        Some(ErrorCode::Cancelled)
    );
    Ok(())
}
