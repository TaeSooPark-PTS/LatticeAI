//! Synthetic conversations, recorded by several cameras, put back together.

use std::f64::consts::PI;

use audio_text_edit::pcm::Pcm;
use audio_text_edit::resample::to_rate;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome, PackError, PackResult};
use serde_json::{json, Value};
use video_multicam_pack::correlate::{locate, RATE};
use video_multicam_pack::VideoMulticam;

const SCENE_RATE: f64 = 24_000.0;

struct Chance(u64);

impl Chance {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// Speech-like sound: syllables with new pitch, length and timbre, some of them breathy.
fn talk(seconds: f64, speaks: impl Fn(f64) -> bool, chance: &mut Chance) -> Vec<f32> {
    let mut samples = Vec::new();
    let mut phase = 0.0;
    while (samples.len() as f64) < seconds * SCENE_RATE {
        let count = (SCENE_RATE * (0.08 + 0.25 * chance.next())) as usize;
        let pitch = 90.0 + 130.0 * chance.next();
        let colour: Vec<f64> = (1..=16).map(|h| chance.next() / f64::from(h)).collect();
        let breath = if chance.next() < 0.3 { 0.4 } else { 0.03 };
        let active = speaks(samples.len() as f64 / SCENE_RATE) && chance.next() < 0.85;
        for n in 0..count {
            let envelope = (PI * n as f64 / count as f64).sin();
            phase += 2.0 * PI * pitch / SCENE_RATE;
            let tone: f64 = colour
                .iter()
                .enumerate()
                .map(|(h, size)| size * (phase * (h + 1) as f64).sin())
                .sum();
            let sound = tone + breath * (chance.next() - 0.5);
            samples.push(if active {
                (sound * envelope * 0.4) as f32
            } else {
                0.0
            });
        }
    }
    samples
}

struct Camera {
    /// Scene time when it starts.
    start: f64,
    seconds: f64,
    /// Its clock runs fast by this much.
    ppm: f64,
    rate: u32,
    /// Noise below the sound, in dB.
    snr: f64,
}

/// Records a scene: echoes, noise, another sample rate and an imprecise clock.
fn record(scene: &[f32], camera: &Camera, chance: &mut Chance) -> Vec<f32> {
    let mut room = scene.to_vec();
    for _ in 0..12 {
        let delay = (SCENE_RATE * (0.004 + 0.09 * chance.next())) as usize;
        let gain = (0.35 * (chance.next() - 0.5)) as f32;
        for (heard, sound) in room[delay..].iter_mut().zip(scene) {
            *heard += gain * sound;
        }
    }
    let clock = f64::from(camera.rate) * (1.0 + camera.ppm * 1e-6);
    let mut samples = Vec::with_capacity((camera.seconds * clock) as usize);
    for n in 0..(camera.seconds * clock) as usize {
        let place = (camera.start + n as f64 / clock) * SCENE_RATE;
        let (index, part) = (place as usize, place.fract());
        let pair = room
            .get(index..index + 2)
            .map_or([0.0; 2], |pair| [pair[0], pair[1]]);
        samples.push(f64::from(pair[0]) * (1.0 - part) + f64::from(pair[1]) * part);
    }
    let power = samples.iter().map(|sample| sample * sample).sum::<f64>() / samples.len() as f64;
    let noise = (power * 12.0).sqrt() * 10.0_f64.powf(-camera.snr / 20.0);
    for sample in &mut samples {
        *sample += (chance.next() - 0.5) * noise;
    }
    samples.iter().map(|sample| *sample as f32).collect()
}

fn wav(samples: &[f32], rate: u32, day_samples: Option<u64>) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|sample| ((sample * 32_767.0) as i16).to_le_bytes())
        .collect();
    let mut file = b"RIFF\0\0\0\0WAVE".to_vec();
    if let Some(time) = day_samples {
        let mut body = vec![0_u8; 602];
        body[338..346].copy_from_slice(&time.to_le_bytes());
        file.extend(b"bext");
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
    }
    file.extend(b"fmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend([1, 0, 1, 0]);
    file.extend(rate.to_le_bytes());
    file.extend((rate * 2).to_le_bytes());
    file.extend([2, 0, 16, 0]);
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    let size = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&size.to_le_bytes());
    file
}

fn run(files: &[Vec<u8>], input: Value) -> PackResult<Outcome> {
    let mut host = MemoryHost::for_pack::<VideoMulticam>()?;
    for (index, file) in files.iter().enumerate() {
        host = host.file("angles", &format!("cam{index}.wav"), "audio/wav", file);
    }
    host.run::<VideoMulticam>("sync", input)
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

#[test]
fn clean_sound_is_within_a_fraction_of_a_frame() -> PackResult<()> {
    three_cameras(40.0, 0.0, 2_024)
}

#[test]
fn a_fast_clock_is_within_a_fraction_of_a_frame() -> PackResult<()> {
    three_cameras(20.0, 50.0, 2_025)
}

#[test]
fn a_slow_clock_and_noise_are_within_a_fraction_of_a_frame() -> PackResult<()> {
    three_cameras(10.0, -50.0, 2_026)
}

#[test]
fn strong_noise_is_within_a_fraction_of_a_frame() -> PackResult<()> {
    three_cameras(3.0, 20.0, 2_027)
}

/// Two cameras join a third one at random times. Checks both ends of every recording.
fn three_cameras(snr: f64, ppm: f64, seed: u64) -> PackResult<()> {
    let mut chance = Chance(seed);
    let scene = talk(80.0, |_| true, &mut chance);
    let mut worst = 0.0_f64;
    let cameras = |snr: f64, ppm: f64, chance: &mut Chance| -> Vec<Camera> {
        [48_000, 44_100, 32_000]
            .into_iter()
            .enumerate()
            .map(|(index, rate)| Camera {
                start: if index == 0 {
                    3.0
                } else {
                    14.0 * chance.next()
                },
                seconds: if index == 0 {
                    90.0
                } else {
                    45.0 + 30.0 * chance.next()
                },
                ppm: if index == 0 { 0.0 } else { ppm },
                rate,
                snr,
            })
            .collect()
    };
    let set = cameras(snr, ppm, &mut chance);
    let files: Vec<Vec<u8>> = set
        .iter()
        .map(|camera| wav(&record(&scene, camera, &mut chance), camera.rate, None))
        .collect();
    let outcome = run(&files, json!({"frame_rate": "59.94"}))?;
    let first = set
        .iter()
        .map(|camera| camera.start)
        .fold(f64::MAX, f64::min);
    for (camera, angle) in set
        .iter()
        .zip(outcome.output["angles"].as_array().into_iter().flatten())
    {
        let drift = angle["drift_ppm"].as_f64().unwrap_or(0.0) * 1e-6;
        let at = |time: f64| {
            let placed = number(&angle["offset_ms"]) / 1_000.0 + time * (1.0 + drift);
            let truth = camera.start - first + time / (1.0 + camera.ppm * 1e-6);
            (placed - truth).abs() * 60_000.0 / 1_001.0
        };
        let clock = camera.seconds * (1.0 + camera.ppm * 1e-6);
        let error = at(0.0).max(at(clock));
        worst = worst.max(error);
        eprintln!(
            "{snr} dB, {ppm} ppm, {} Hz: {error:.3} frames at 59.94, drift {}, strength {}",
            camera.rate, angle["drift_ppm"], angle["strength"]
        );
    }
    eprintln!("worst {worst:.4} frames at 59.94 fps");
    assert!(worst <= 0.5, "{worst}");
    Ok(())
}

#[test]
fn unrelated_sound_is_not_forced_together() -> PackResult<()> {
    let host = MemoryHost::for_pack::<VideoMulticam>()?;
    let mut chance = Chance(9);
    for round in 0..2 {
        let mut sounds = Vec::new();
        for seconds in [80.0, 40.0] {
            let sound = talk(seconds, |_| true, &mut chance);
            sounds.push(to_rate(
                &host,
                Pcm::from_samples(&sound, 1, SCENE_RATE as u32)?,
                RATE,
            )?);
        }
        let [long, short] = &mut sounds[..] else {
            return Err(PackError::internal("two sounds"));
        };
        let found = locate(&host, long, short)?;
        assert!(found.is_none(), "round {round}: {found:?}");
    }
    Ok(())
}

#[test]
fn timecode_places_what_sound_cannot() -> PackResult<()> {
    let mut chance = Chance(4);
    let quiet = |seconds: f64, chance: &mut Chance| -> Vec<f32> {
        (0..(seconds * 8_000.0) as usize)
            .map(|_| ((chance.next() - 0.5) * 0.01) as f32)
            .collect()
    };
    let files = [
        wav(&quiet(20.0, &mut chance), 8_000, None),
        wav(&quiet(20.0, &mut chance), 8_000, None),
        wav(&quiet(20.0, &mut chance), 8_000, Some(8_000 * 36_010)),
    ];
    let input = json!({
        "frame_rate": "25",
        "angles": [
            {"timecode": "10:00:00:00", "frame_rate": "25"},
            {"timecode": "10:00:04:12", "frame_rate": "25"}
        ]
    });
    let outcome = run(&files, input)?;
    let angles = &outcome.output["angles"];
    for (index, frames) in [0, 112, 250].into_iter().enumerate() {
        assert_eq!(angles[index]["offset_frames"], json!(frames));
    }
    assert_eq!(angles[2]["method"], "timecode");
    let error = run(&files[..2], json!({})).err();
    assert_eq!(error.map(|error| error.code), Some(ErrorCode::NotFound));
    Ok(())
}

#[test]
fn a_wrong_timecode_is_reported_and_chains_work() -> PackResult<()> {
    let mut chance = Chance(31);
    let scene = talk(80.0, |_| true, &mut chance);
    let mut camera = |start: f64, seconds: f64| {
        let camera = Camera {
            start,
            seconds,
            ppm: 0.0,
            rate: 16_000,
            snr: 25.0,
        };
        record(&scene, &camera, &mut chance)
    };
    let files = [
        wav(&camera(0.0, 40.0), 16_000, Some(16_000 * 100)),
        wav(&camera(25.0, 35.0), 16_000, Some(16_000 * 126)),
        wav(&camera(45.0, 30.0), 16_000, None),
    ];
    let outcome = run(&files, json!({"frame_rate": "25", "reference": 0}))?;
    let angles = &outcome.output["angles"];
    assert_eq!(angles[1]["offset_frames"], json!(625));
    assert_eq!(angles[2]["offset_frames"], json!(1_125));
    assert!((number(&angles[1]["timecode_error_frames"]) - 25.0).abs() <= 0.2);
    assert!(outcome.output["warnings"][0]
        .as_str()
        .is_some_and(|warning| warning.contains("cam1.wav")));
    Ok(())
}

#[test]
fn the_picture_follows_the_speaker() -> PackResult<()> {
    let mut chance = Chance(12);
    let turns = [(0, 0.0), (1, 11.0), (0, 24.0), (1, 33.0), (0, 50.0)];
    let speaker = |time: f64| {
        turns
            .iter()
            .rev()
            .find(|(_, from)| time >= *from)
            .map(|(who, _)| *who)
    };
    let voices = [0, 1].map(|who| talk(60.0, |time| speaker(time) == Some(who), &mut chance));
    let starts = [0.0, 2.52];
    let files: Vec<Vec<u8>> = [0, 1]
        .into_iter()
        .map(|who| {
            let near = |n: usize, who: usize| voices[who].get(n).copied().unwrap_or(0.0);
            let scene: Vec<f32> = (0..voices[0].len())
                .map(|n| near(n, who) + 0.25 * near(n, 1 - who))
                .collect();
            let camera = Camera {
                start: starts[who],
                seconds: 60.0 - starts[who],
                ppm: 0.0,
                rate: 16_000,
                snr: 25.0,
            };
            wav(&record(&scene, &camera, &mut chance), 16_000, None)
        })
        .collect();
    let outcome = run(&files, json!({"frame_rate": "25"}))?;
    let shots = outcome.output["shots"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut right = 0;
    for shot in &shots {
        let frames = |field: &str| shot[field].as_i64().unwrap_or(-1);
        let angle = shot["angle"].as_u64().unwrap_or(9) as usize;
        for frame in frames("start_frame")..frames("end_frame") {
            right += usize::from(speaker(frame as f64 / 25.0) == Some(angle));
        }
        let expected = frames("start_frame") - (starts[angle] * 25.0) as i64;
        assert!((frames("source_frame") - expected).abs() <= 1);
    }
    let part = right as f64 / 1_500.0;
    eprintln!(
        "{} shots, right angle {:.1} percent of the time",
        shots.len(),
        part * 100.0
    );
    assert_eq!(shots.len(), 5);
    assert!(part > 0.95, "{part}");
    let Content::Inline(list) = &outcome.files[0].content else {
        return Err(PackError::internal("the list is a file"));
    };
    let list = String::from_utf8_lossy(&list.0).into_owned();
    assert!(list.starts_with("TITLE: multicam\nFCM: NON-DROP FRAME\n"));
    assert_eq!(list.matches("* FROM CLIP NAME: cam").count(), 5);
    Ok(())
}
