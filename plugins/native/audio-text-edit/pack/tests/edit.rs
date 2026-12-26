//! Edits of synthetic speech, measured in samples.

use std::f64::consts::PI;

use audio_text_edit::edl::{Clip, Edl, EdlSource, EDL_FORMAT};
use audio_text_edit::pcm::Pcm;
use audio_text_edit::render::render;
use audio_text_edit::source::decode;
use audio_text_edit_pack::AudioTextEdit;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome, Pack, PackError, PackResult};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const RATE: u32 = 48_000;

struct Chance(u64);

impl Chance {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn below(&mut self, limit: usize) -> usize {
        ((self.next() * limit as f64) as usize).min(limit - 1)
    }
}

struct Speech {
    samples: Vec<f32>,
    /// Start and end of every word in milliseconds.
    words: Vec<(u64, u64)>,
}

/// Voiced words with moving pitch over a noise floor of about -66 dB. Some words touch.
fn speech(words: usize, chance: &mut Chance) -> Speech {
    let mut samples = Vec::new();
    let mut times = Vec::new();
    let mut phase = 0.0;
    let quiet = |samples: &mut Vec<f32>, ms: u64, chance: &mut Chance| {
        for _ in 0..ms * 48 {
            samples.push(((chance.next() - 0.5) * 0.001) as f32);
        }
    };
    quiet(&mut samples, 300, chance);
    let mut touched = false;
    for _ in 0..words {
        let start = samples.len() as u64 / 48;
        let length = 120 + chance.below(300) as u64;
        let pitch = 95.0 + chance.next() * 130.0;
        let touches = chance.next() < 0.3;
        let count = length * 48;
        for n in 0..count {
            let place = n as f64 / count as f64;
            let level = |touching: bool| if touching { 0.35 } else { 0.0 };
            let ground = if place < 0.5 {
                level(touched)
            } else {
                level(touches)
            };
            let envelope = ground + (1.0 - ground) * (PI * place).sin().powi(2);
            phase += 2.0 * PI * pitch / f64::from(RATE);
            let voice: f64 = (1..=14)
                .map(|harmonic| (phase * f64::from(harmonic)).sin() / f64::from(harmonic))
                .sum();
            let hiss = (chance.next() - 0.5) * 0.001;
            samples.push((voice * envelope * 0.22 + hiss) as f32);
        }
        times.push((start, start + length));
        touched = touches;
        if !touches {
            let pause = 20 + chance.below(260) as u64;
            quiet(&mut samples, pause, chance);
        }
    }
    quiet(&mut samples, 400, chance);
    Speech {
        samples,
        words: times,
    }
}

fn wav(samples: &[f32], channels: u16) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|sample| ((sample * 32_768.0).round() as i16).to_le_bytes())
        .collect();
    let mut file = b"RIFF".to_vec();
    file.extend((data.len() as u32 + 36).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend(1_u16.to_le_bytes());
    file.extend(channels.to_le_bytes());
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * u32::from(channels) * 2).to_le_bytes());
    file.extend((channels * 2).to_le_bytes());
    file.extend(16_u16.to_le_bytes());
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

fn transcript(words: &[(u64, u64)]) -> Value {
    words
        .chunks(5)
        .enumerate()
        .map(|(number, chunk)| {
            let words: Vec<Value> = chunk
                .iter()
                .enumerate()
                .map(|(at, (start, end))| {
                    json!({"start_ms": start, "end_ms": end, "text": format!("w{}", number * 5 + at)})
                })
                .collect();
            json!({
                "start_ms": chunk[0].0,
                "end_ms": chunk[chunk.len() - 1].1,
                "text": "",
                "words": words
            })
        })
        .collect()
}

fn result_bytes(outcome: &Outcome) -> PackResult<Vec<u8>> {
    match outcome.files.first().map(|file| &file.content) {
        Some(Content::Inline(bytes)) => Ok(bytes.0.clone()),
        Some(Content::File(path)) => {
            let bytes = std::fs::read(path);
            drop(std::fs::remove_file(path));
            bytes.map_err(|error| PackError::internal(error.to_string()))
        }
        None => Err(PackError::internal("no file")),
    }
}

fn host(bytes: &[u8]) -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<AudioTextEdit>()?.file("audio", "talk.wav", "audio/wav", bytes))
}

/// Largest fourth difference: smooth speech has almost none, a click has a lot.
fn roughness(samples: &[f32]) -> f64 {
    samples
        .windows(5)
        .map(|w| {
            let at = |index: usize| f64::from(w[index]);
            (at(0) - 4.0 * at(1) + 6.0 * at(2) - 4.0 * at(3) + at(4)).abs()
        })
        .fold(0.0, f64::max)
}

fn around(samples: &[f32], ms: u64) -> &[f32] {
    let middle = ms as usize * 48;
    &samples[middle.saturating_sub(720)..(middle + 720).min(samples.len())]
}

#[test]
fn hundreds_of_cuts_make_no_click() -> PackResult<()> {
    let mut chance = Chance(11);
    let (mut cuts, mut worst, mut blunt_worst, mut blunt_heard, mut blunt_cuts) =
        (0, 0.0_f64, 0.0_f64, 0, 0);
    for _ in 0..25 {
        let speech = speech(60, &mut chance);
        let edits: Vec<Value> = (0..24)
            .map(|number| {
                let from = chance.below(57);
                let to = from + chance.below(3);
                if number % 3 == 0 {
                    json!({"op": "move", "from": from, "to": to})
                } else {
                    json!({"op": "delete", "from": from, "to": to})
                }
            })
            .collect();
        let host = host(&wav(&speech.samples, 1))?;
        let outcome = host.run::<AudioTextEdit>(
            "edit",
            json!({"transcript": transcript(&speech.words), "edits": edits, "format": "float32"}),
        )?;
        let result = MemoryHost::for_pack::<AudioTextEdit>()?.file(
            "audio",
            "result.wav",
            "audio/wav",
            &result_bytes(&outcome)?,
        );
        let blob = result.request("plan", json!({})).blobs[0].clone();
        let mut heard = decode(&result, &blob)?;
        let samples = heard.to_vec()?;
        let normal = roughness(&speech.samples);
        let places: Vec<u64> = serde_json::from_value(outcome.output["cuts_ms"].clone())?;
        for place in &places {
            worst = worst.max(roughness(around(&samples, *place)) / normal);
        }
        cuts += places.len();
        for pair in speech.words.windows(3) {
            let (out, back) = (
                (pair[0].0 + 37) as usize * 48,
                (pair[2].0 + 61) as usize * 48,
            );
            let mut cut = speech.samples[out - 720..out].to_vec();
            cut.extend(&speech.samples[back..back + 720]);
            let ratio = roughness(&cut) / normal;
            blunt_worst = blunt_worst.max(ratio);
            blunt_heard += usize::from(ratio > 1.5);
            blunt_cuts += 1;
        }
    }
    eprintln!(
        "{cuts} cuts, worst roughness {worst:.3} of the recording; \
         blunt cuts reach {blunt_worst:.1}, {blunt_heard} of {blunt_cuts} above 1.5"
    );
    assert!(cuts > 300, "{cuts}");
    assert!(worst <= 1.1, "{worst}");
    assert!(blunt_heard * 2 > blunt_cuts);
    Ok(())
}

#[test]
fn the_recording_stays_as_it_is() -> PackResult<()> {
    let speech = speech(12, &mut Chance(5));
    let bytes = wav(&speech.samples, 1);
    let before = Sha256::digest(&bytes);
    let path = std::env::temp_dir().join(format!("audio-text-edit-{}.wav", std::process::id()));
    let io = |error: std::io::Error| PackError::internal(error.to_string());
    std::fs::write(&path, &bytes).map_err(io)?;
    let mut permissions = std::fs::metadata(&path).map_err(io)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).map_err(io)?;
    let host = host(&bytes)?;
    let mut request = host.request(
        "edit",
        json!({"transcript": transcript(&speech.words), "edits": [{"op": "delete", "from": 2, "to": 4}]}),
    );
    request.blobs[0].path = Some(path.to_string_lossy().into_owned());
    let outcome = AudioTextEdit.invoke(&host, &request)?;
    let after = Sha256::digest(std::fs::read(&path).map_err(io)?);
    drop(std::fs::remove_file(&path));
    assert_eq!(before, after);
    assert_ne!(result_bytes(&outcome)?, bytes);
    Ok(())
}

#[test]
fn no_change_gives_back_the_same_samples() -> PackResult<()> {
    let speech = speech(8, &mut Chance(9));
    let stereo: Vec<f32> = speech
        .samples
        .iter()
        .flat_map(|s| [*s, -*s * 0.5])
        .collect();
    let bytes = wav(&stereo, 2);
    let outcome = host(&bytes)?.run::<AudioTextEdit>(
        "edit",
        json!({"transcript": transcript(&speech.words), "edits": [], "format": "pcm16"}),
    )?;
    assert_eq!(result_bytes(&outcome)?, bytes);
    assert_eq!(outcome.output["cuts_ms"], json!([]));
    Ok(())
}

#[test]
fn moved_words_are_found_at_their_new_times() -> PackResult<()> {
    let mut chance = Chance(21);
    let speech = speech(30, &mut chance);
    let host = host(&wav(&speech.samples, 1))?;
    let input = json!({
        "transcript": transcript(&speech.words),
        "edits": [
            {"op": "move", "by": "segment", "from": 4, "to": 4, "before": 1},
            {"op": "delete", "from": 7, "to": 8},
            {"op": "delete", "by": "segment", "from": 3, "to": 3}
        ],
        "format": "float32"
    });
    let outcome = host.run::<AudioTextEdit>("edit", input)?;
    let result = MemoryHost::for_pack::<AudioTextEdit>()?.file(
        "audio",
        "r.wav",
        "audio/wav",
        &result_bytes(&outcome)?,
    );
    let blob = result.request("plan", json!({})).blobs[0].clone();
    let samples = decode(&result, &blob)?.to_vec()?;
    let mut order = Vec::new();
    for segment in outcome.output["transcript"]
        .as_array()
        .into_iter()
        .flatten()
    {
        for word in segment["words"].as_array().into_iter().flatten() {
            let number: usize = word["text"]
                .as_str()
                .and_then(|text| text[1..].parse().ok())
                .ok_or_else(|| PackError::internal("no number"))?;
            order.push(number);
            let (start, end) = speech.words[number];
            let middle = |from: u64, to: u64| (from + to) as usize * 24;
            let old = middle(start, end);
            let new = middle(
                word["start_ms"].as_u64().unwrap_or(0),
                word["end_ms"].as_u64().unwrap_or(0),
            );
            let best = (-800_i64..=800)
                .min_by(|a, b| {
                    let error = |shift: &i64| -> f64 {
                        (0..1_000)
                            .map(|n| {
                                let a = speech.samples[old + n];
                                let b = samples[(new as i64 + shift) as usize + n];
                                f64::from(a - b).powi(2)
                            })
                            .sum()
                    };
                    error(a).total_cmp(&error(b))
                })
                .unwrap_or(i64::MAX);
            let trimmed = (end - start) as i64 * 48
                - (word["end_ms"].as_i64().unwrap_or(0) - word["start_ms"].as_i64().unwrap_or(0))
                    * 48;
            assert!(trimmed <= 960, "word {number} lost {trimmed} samples");
            assert!(
                best.abs() <= 48 + trimmed / 2,
                "word {number} is off by {best} samples"
            );
        }
    }
    let expected: Vec<usize> = (0..5)
        .chain(20..25)
        .chain([5, 6, 9])
        .chain(10..15)
        .chain(25..30)
        .collect();
    assert_eq!(order, expected);
    let heard = samples.len() as u64 / 48;
    assert!(heard.abs_diff(outcome.output["duration_ms"].as_u64().unwrap_or(0)) <= 1);
    Ok(())
}

#[test]
fn a_blend_never_gets_louder_or_dips_for_the_same_tone() -> PackResult<()> {
    let tone: Vec<f32> = (0..RATE)
        .map(|n| (2.0 * PI * 200.0 * f64::from(n) / f64::from(RATE)).sin() as f32 * 0.8)
        .collect();
    let mut pcm = Pcm::from_samples(&tone, 1, RATE)?;
    let edl = Edl {
        schema: EDL_FORMAT.into(),
        source: EdlSource {
            name: String::new(),
            sha256: String::new(),
            sample_rate: RATE,
            channels: 1,
            frames: u64::from(RATE),
        },
        crossfade: 480,
        clips: vec![
            Clip {
                start: 0,
                end: 9_600,
            },
            Clip {
                start: 24_000,
                end: 48_000,
            },
        ],
    };
    let mut heard = Vec::new();
    render(&host(&[])?, &edl, &mut pcm, |samples| {
        heard.extend_from_slice(samples);
        Ok(())
    })?;
    assert_eq!(heard.len() as u64, edl.frames());
    let worst = heard
        .iter()
        .zip(&tone)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-5, "{worst}");
    Ok(())
}

#[test]
fn an_edit_belongs_to_one_recording() -> PackResult<()> {
    let speech = speech(6, &mut Chance(3));
    let first = host(&wav(&speech.samples, 1))?;
    let plan = first.run::<AudioTextEdit>(
        "plan",
        json!({"transcript": transcript(&speech.words), "edits": [{"op": "keep_text", "text": "w0 w2 w3"}]}),
    )?;
    let edl = &plan.output["edl"];
    assert_eq!(edl["clips"].as_array().map(Vec::len), Some(2));
    first.run::<AudioTextEdit>("render", json!({"edl": edl}))?;
    let other = host(&wav(&speech.samples[1..], 1))?;
    let error = other
        .run::<AudioTextEdit>("render", json!({"edl": edl}))
        .err();
    assert_eq!(error.map(|error| error.code), Some(ErrorCode::Conflict));
    let mut wrong = edl.clone();
    wrong["clips"][0]["end"] = json!(u64::MAX);
    let error = first
        .run::<AudioTextEdit>("render", json!({"edl": wrong}))
        .err();
    assert_eq!(error.map(|error| error.code), Some(ErrorCode::InvalidInput));
    Ok(())
}
