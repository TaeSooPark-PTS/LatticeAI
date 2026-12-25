//! Made-up speech with known damage.

use std::f32::consts::TAU;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Bytes, Content, ErrorCode, Outcome, PackError, PackResult};
use serde_json::{json, Value};
use voice_restore_pack::VoiceRestore;

const SECONDS: usize = 6;

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 16) as f32 / 32_768.0 - 1.0
    }
}

/// Syllables with a gliding voice, formants and pauses.
fn speech(rate: u32) -> Vec<f32> {
    let mut phase = 0.0_f32;
    (0..rate as usize * SECONDS)
        .map(|at| {
            let time = at as f32 / rate as f32;
            let pitch = 130.0 + 25.0 * (TAU * 0.7 * time).sin();
            phase = (phase + pitch / rate as f32).fract();
            let syllable = (TAU * 1.7 * time).sin().max(0.0).powf(0.6);
            let formant = 600.0 + 250.0 * (TAU * 0.9 * time).sin();
            let voice: f32 = (1..24)
                .map(|harmonic| {
                    let frequency = harmonic as f32 * pitch;
                    let near =
                        |center: f32, width: f32| (-((frequency - center) / width).powi(2)).exp();
                    let strength = near(formant, 220.0) + 0.5 * near(1_700.0, 300.0) + 0.05;
                    strength * (TAU * harmonic as f32 * phase).sin()
                })
                .sum();
            0.16 * syllable * voice
        })
        .collect()
}

fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend((samples.len() as u32 * 4 + 36).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x03\0\x01\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 4).to_le_bytes());
    wav.extend(b"\x04\0\x20\0data");
    wav.extend((samples.len() as u32 * 4).to_le_bytes());
    wav.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    wav
}

fn file(outcome: &Outcome, name: &str) -> PackResult<Vec<u8>> {
    let found = outcome.files.iter().find(|file| file.name == name);
    match found.map(|file| &file.content) {
        Some(Content::Inline(Bytes(bytes))) => Ok(bytes.clone()),
        Some(Content::File(path)) => {
            let bytes =
                std::fs::read(path).map_err(|error| PackError::internal(error.to_string()))?;
            std::fs::remove_file(path).map_err(|error| PackError::internal(error.to_string()))?;
            Ok(bytes)
        }
        None => Err(PackError::internal("the file is missing")),
    }
}

/// Restores a damaged recording and gives the SI-SDR before and after.
fn gain(
    clean: &[f32],
    damaged: &[f32],
    rate: u32,
    host: MemoryHost,
    input: Value,
) -> PackResult<(f64, f64, Value)> {
    let host = host.file("recording", "녹음.wav", "audio/wav", &wav(damaged, rate));
    let outcome = host.run::<VoiceRestore>("restore", input)?;
    let measured = MemoryHost::for_pack::<VoiceRestore>()?
        .file("clean", "clean.wav", "audio/wav", &wav(clean, rate))
        .file("recording", "녹음.wav", "audio/wav", &wav(damaged, rate))
        .file(
            "restored",
            "restored.wav",
            "audio/wav",
            &file(&outcome, "restored.wav")?,
        )
        .run::<VoiceRestore>("measure", json!({}))?
        .output;
    let number = |name: &str| measured[name].as_f64().unwrap_or(f64::NAN);
    Ok((
        number("si_sdr_before_db"),
        number("si_sdr_after_db"),
        outcome.output,
    ))
}

fn refused<T>(result: PackResult<T>) -> PackError {
    match result {
        Ok(_) => PackError::internal("it was accepted"),
        Err(error) => error,
    }
}

#[test]
fn steady_noise_gets_lower() -> PackResult<()> {
    for rate in [16_000, 48_000] {
        let clean = speech(rate);
        for (strength, least) in [(0.02, 3.0), (0.05, 5.0), (0.1, 7.0)] {
            let mut noise = Noise(5);
            let noisy: Vec<f32> = clean
                .iter()
                .map(|sample| sample + strength * noise.next())
                .collect();
            let host = MemoryHost::for_pack::<VoiceRestore>()?;
            let (before, after, _) = gain(&clean, &noisy, rate, host, json!({}))?;
            eprintln!("noise {strength} at {rate} Hz: {before:.2} dB -> {after:.2} dB");
            assert!(after > before + least, "{before} {after}");
        }
    }
    Ok(())
}

#[test]
fn cut_waves_are_rebuilt() -> PackResult<()> {
    let rate = 16_000;
    let clean = speech(rate);
    let peak = clean
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    for share in [0.4, 0.6, 0.8] {
        let limit = peak * share;
        let cut: Vec<f32> = clean
            .iter()
            .map(|sample| sample.clamp(-limit, limit))
            .collect();
        let host = MemoryHost::for_pack::<VoiceRestore>()?;
        let (before, after, output) = gain(&clean, &cut, rate, host, json!({"noise": "off"}))?;
        eprintln!(
            "cut at {share}: {before:.2} dB -> {after:.2} dB, {}",
            output["repaired_samples"]
        );
        assert!(after > before + 5.0, "{before} {after}");
    }
    let host = MemoryHost::for_pack::<VoiceRestore>()?;
    let (_, after, output) = gain(&clean, &clean, rate, host, json!({"noise": "off"}))?;
    assert_eq!(output["repaired_samples"], 0);
    assert!(after > 100.0, "{after}");
    Ok(())
}

/// The model gets the documented form, and its answer reaches the file at every rate.
#[test]
fn the_model_cleans_the_band_it_knows() -> PackResult<()> {
    for rate in [8_000, 16_000, 44_100] {
        let clean = speech(rate);
        let mut noise = Noise(9);
        let noisy: Vec<f32> = clean
            .iter()
            .map(|sample| sample + 0.05 * noise.next())
            .collect();
        let host = MemoryHost::for_pack::<VoiceRestore>()?.inference(|request| {
            let mut tensor = request.inputs[0].clone();
            assert_eq!(
                (tensor.shape[0], tensor.shape[1], tensor.shape[3]),
                (1, 257, 2)
            );
            assert!(tensor.shape[2] <= 600);
            let frames = tensor.shape[2] as usize;
            let Content::Inline(Bytes(bytes)) = &mut tensor.data else {
                return Err(PackError::internal("no data"));
            };
            for (at, value) in bytes.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                if at / frames > 80 {
                    *value = [0; 8];
                }
            }
            Ok(vec![tensor])
        });
        let (before, after, _) = gain(&clean, &noisy, rate, host, json!({"noise": "neural"}))?;
        eprintln!("model at {rate} Hz: {before:.2} dB -> {after:.2} dB");
        assert!(after > before + 1.5, "{before} {after}");
    }
    Ok(())
}

#[test]
fn a_missing_or_odd_model_is_told() -> PackResult<()> {
    let sound = wav(&speech(16_000)[..16_000], 16_000);
    let host = || {
        Ok::<_, PackError>(MemoryHost::for_pack::<VoiceRestore>()?.file(
            "recording",
            "a.wav",
            "audio/wav",
            &sound,
        ))
    };
    let input = json!({"noise": "neural"});
    assert_eq!(
        refused(host()?.run::<VoiceRestore>("restore", input.clone())).code,
        ErrorCode::Unavailable
    );
    let odd = host()?.inference(|_| Ok(Vec::new()));
    assert_eq!(
        refused(odd.run::<VoiceRestore>("restore", input)).code,
        ErrorCode::Internal
    );
    Ok(())
}

#[test]
fn both_sides_are_equally_loud() -> PackResult<()> {
    let clean = speech(16_000);
    let quiet: Vec<f32> = clean.iter().map(|sample| sample * 0.2).collect();
    let outcome = MemoryHost::for_pack::<VoiceRestore>()?
        .file("recording", "a.wav", "audio/wav", &wav(&clean, 16_000))
        .file("restored", "b.wav", "audio/wav", &wav(&quiet, 16_000))
        .run::<VoiceRestore>("listen", json!({"start_ms": 1000, "length_ms": 3000}))?;
    assert_eq!(outcome.output["duration_ms"], 3_000);
    assert_eq!(outcome.output["difference_db"], 13.98);
    let level = |name: &str| -> PackResult<f64> {
        let bytes = file(&outcome, name)?;
        let samples = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|two| f64::from(i16::from_le_bytes(*two)));
        Ok(samples.map(|sample| sample * sample).sum::<f64>().log10() * 10.0)
    };
    assert!((level("a-original.wav")? - level("b-restored.wav")?).abs() < 0.05);
    Ok(())
}
