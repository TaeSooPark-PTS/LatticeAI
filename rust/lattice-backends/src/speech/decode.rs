use std::io::Cursor;

use lattice_harness_api::{HarnessError, HarnessResult};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub const WHISPER_SAMPLE_RATE: u32 = 16_000;

pub const SUPPORTED_AUDIO_EXTENSIONS: &[&str] = &[
    "aac", "flac", "m4a", "mka", "mkv", "mp3", "mp4", "oga", "ogg", "wav", "webm",
];

pub const MAX_AUDIO_BYTES: usize = 50 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub source_rate: u32,
    pub channels: usize,
    pub duration_ms: u64,
}

pub fn extension_of(filename: Option<&str>, mime: Option<&str>) -> Option<String> {
    let from_name = filename
        .and_then(|name| name.rsplit_once('.').map(|(_, ext)| ext))
        .map(|ext| ext.trim().to_ascii_lowercase())
        .filter(|ext| !ext.is_empty() && ext.len() <= 8);
    from_name.or_else(|| {
        let subtype = mime?.split(';').next()?.split('/').nth(1)?.trim();
        let ext = match subtype.to_ascii_lowercase().as_str() {
            "mpeg" | "mp3" => "mp3",
            "x-m4a" | "m4a" | "mp4" | "aac" => "m4a",
            "x-wav" | "wav" | "wave" | "vnd.wave" => "wav",
            "flac" | "x-flac" => "flac",
            "ogg" | "vorbis" => "ogg",
            "webm" => "webm",
            _ => return None,
        };
        Some(ext.to_string())
    })
}

fn decode_error(detail: impl std::fmt::Display) -> HarnessError {
    HarnessError::invalid(format!("audio could not be decoded: {detail}"))
}

pub fn decode_to_mono_16k(bytes: &[u8], extension: Option<&str>) -> HarnessResult<DecodedAudio> {
    if bytes.is_empty() {
        return Err(HarnessError::invalid("audio payload is empty"));
    }
    if bytes.len() > MAX_AUDIO_BYTES {
        return Err(HarnessError::invalid(format!(
            "audio is {} bytes; the limit is {MAX_AUDIO_BYTES} bytes",
            bytes.len()
        )));
    }
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes.to_vec())), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(decode_error)?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| decode_error("no audio track"))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or_else(|| decode_error("the audio track has no codec parameters"))?
        .clone();
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(decode_error)?;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut scratch: Vec<f32> = Vec::new();
    let mut rate = params.sample_rate.unwrap_or(0);
    let mut channels = params.channels.as_ref().map_or(0, |layout| layout.count());
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break
            }
            Err(error) => return Err(decode_error(error)),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                rate = buffer.spec().rate();
                channels = buffer.spec().channels().count();
                buffer.copy_to_vec_interleaved(&mut scratch);
                interleaved.extend_from_slice(&scratch);
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(error) => return Err(decode_error(error)),
        }
    }
    if rate == 0 || channels == 0 || interleaved.is_empty() {
        return Err(decode_error("the stream decoded to no samples"));
    }
    let mono = downmix(&interleaved, channels);
    let duration_ms = (mono.len() as u64).saturating_mul(1000) / u64::from(rate);
    Ok(DecodedAudio {
        samples: resample(&mono, rate, WHISPER_SAMPLE_RATE),
        source_rate: rate,
        channels,
        duration_ms,
    })
}

pub fn downmix(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    let scale = 1.0 / channels as f32;
    interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() * scale)
        .collect()
}

pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() || from == 0 || to == 0 {
        return samples.to_vec();
    }
    let ratio = f64::from(from) / f64::from(to);
    let cutoff = (1.0 / ratio).min(1.0) * 0.94;
    let half_taps = (SINC_ZERO_CROSSINGS / cutoff).ceil() as isize;
    let out_len = ((samples.len() as f64) / ratio).floor() as usize;
    let last = samples.len() as isize - 1;
    (0..out_len)
        .map(|index| {
            let center = index as f64 * ratio;
            let base = center.floor() as isize;
            let mut acc = 0.0f64;
            let mut norm = 0.0f64;
            for tap in (base - half_taps + 1)..=(base + half_taps) {
                let distance = center - tap as f64;
                let weight = windowed_sinc(distance, cutoff, half_taps as f64);
                if weight == 0.0 {
                    continue;
                }
                let sample = samples[tap.clamp(0, last) as usize];
                acc += f64::from(sample) * weight;
                norm += weight;
            }
            if norm.abs() > f64::EPSILON {
                (acc / norm) as f32
            } else {
                0.0
            }
        })
        .collect()
}

const SINC_ZERO_CROSSINGS: f64 = 12.0;

fn windowed_sinc(distance: f64, cutoff: f64, half_width: f64) -> f64 {
    if distance.abs() >= half_width {
        return 0.0;
    }
    let x = distance * cutoff;
    let sinc = if x.abs() < 1e-9 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    };
    let phase = std::f64::consts::PI * (distance / half_width + 1.0);
    let blackman = 0.42 - 0.5 * phase.cos() + 0.08 * (2.0 * phase).cos();
    cutoff * sinc * blackman
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn wav_bytes(rate: u32, channels: u16, frames: &[i16]) -> Vec<u8> {
        let data_len = (frames.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        out.extend_from_slice(&(channels * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for frame in frames {
            out.extend_from_slice(&frame.to_le_bytes());
        }
        out
    }

    #[test]
    fn a_stereo_48k_wav_decodes_to_16k_mono() {
        let frames: Vec<i16> = (0..48_000 * 2)
            .map(|index| if index % 2 == 0 { 16_000 } else { -16_000 })
            .collect();
        let decoded =
            decode_to_mono_16k(&wav_bytes(48_000, 2, &frames), Some("wav")).expect("decode");
        assert_eq!(decoded.source_rate, 48_000);
        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.duration_ms, 1_000);
        assert_eq!(decoded.samples.len(), 16_000);
        assert!(decoded.samples.iter().all(|sample| sample.abs() < 1e-3));
    }

    #[test]
    fn a_constant_signal_survives_resampling() {
        let samples = vec![0.5f32; 44_100];
        let out = resample(&samples, 44_100, 16_000);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|value| (value - 0.5).abs() < 1e-4));
        assert_eq!(resample(&samples, 16_000, 16_000).len(), 44_100);
    }

    #[test]
    fn garbage_and_empty_payloads_are_rejected() {
        assert!(decode_to_mono_16k(&[], Some("wav")).is_err());
        let error = decode_to_mono_16k(b"definitely not audio", Some("mp3")).expect_err("bad");
        assert!(error.to_string().contains("audio could not be decoded"));
    }

    #[test]
    fn extensions_come_from_the_name_then_the_mime() {
        assert_eq!(extension_of(Some("memo.M4A"), None).as_deref(), Some("m4a"));
        assert_eq!(
            extension_of(None, Some("audio/mpeg; codecs=mp3")).as_deref(),
            Some("mp3")
        );
        assert_eq!(
            extension_of(Some("noext"), Some("audio/x-wav")).as_deref(),
            Some("wav")
        );
        assert_eq!(extension_of(None, Some("video/quicktime")), None);
    }

    #[test]
    fn high_frequencies_above_the_new_nyquist_are_suppressed() {
        let rate = 48_000.0f32;
        let tone = |freq: f32| -> Vec<f32> {
            (0..48_000)
                .map(|n| (2.0 * std::f32::consts::PI * freq * n as f32 / rate).sin())
                .collect()
        };
        let rms = |values: &[f32]| {
            (values.iter().map(|v| v * v).sum::<f32>() / values.len() as f32).sqrt()
        };
        let passed = resample(&tone(440.0), 48_000, 16_000);
        let aliased = resample(&tone(12_000.0), 48_000, 16_000);
        assert!(rms(&passed[100..15_900]) > 0.6);
        assert!(rms(&aliased[100..15_900]) < 0.05);
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
        assert_eq!(downmix(&[0.25], 1), vec![0.25]);
    }
}
