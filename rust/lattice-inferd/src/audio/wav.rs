use lattice_harness_api::{HarnessError, HarnessResult};

const PCM: u16 = 1;
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;

/// A recording as one channel of samples from -1 to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub rate: u32,
    pub samples: Vec<f32>,
}

fn invalid(detail: &str) -> HarnessError {
    HarnessError::invalid(format!("WAV recording: {detail}"))
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

struct Format {
    float: bool,
    channels: usize,
    rate: u32,
    bytes: usize,
}

impl Format {
    fn read(chunk: &[u8]) -> HarnessResult<Self> {
        let field = |at| u16_at(chunk, at).ok_or_else(|| invalid("the format is cut off"));
        let tag = match field(0)? {
            EXTENSIBLE => field(24)?,
            tag => tag,
        };
        let format = Self {
            float: tag == FLOAT,
            channels: usize::from(field(2)?),
            rate: u32_at(chunk, 4).ok_or_else(|| invalid("the format is cut off"))?,
            bytes: usize::from(field(14)?) / 8,
        };
        let known = matches!((tag, format.bytes), (PCM, 1..=4) | (FLOAT, 4));
        if !known
            || !(1..=32).contains(&format.channels)
            || !(4_000..=384_000).contains(&format.rate)
        {
            return Err(invalid("this kind of sound is not supported"));
        }
        Ok(format)
    }

    fn sample(&self, bytes: &[u8]) -> f32 {
        match *bytes {
            [a, b, c, d] if self.float => {
                let value = f32::from_le_bytes([a, b, c, d]);
                if value.is_finite() {
                    value.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            }
            [a] => (f32::from(a) - 128.0) / 128.0,
            [a, b] => f32::from(i16::from_le_bytes([a, b])) / 32_768.0,
            [a, b, c] => i32::from_le_bytes([0, a, b, c]) as f32 / 2_147_483_648.0,
            [a, b, c, d] => i32::from_le_bytes([a, b, c, d]) as f32 / 2_147_483_648.0,
            _ => 0.0,
        }
    }
}

/// Reads a RIFF WAV file and mixes its channels into one.
pub fn read_wav(bytes: &[u8]) -> HarnessResult<Recording> {
    if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(invalid("this is not one"));
    }
    let mut format = None;
    let mut at = 12;
    while let (Some(name), Some(size)) = (bytes.get(at..at + 4), u32_at(bytes, at + 4)) {
        let start = at + 8;
        let end = start.saturating_add(size as usize).min(bytes.len());
        let chunk = bytes.get(start..end).unwrap_or_default();
        match name {
            b"fmt " => format = Some(Format::read(chunk)?),
            b"data" => {
                let format = format.ok_or_else(|| invalid("the format is missing"))?;
                let samples = chunk
                    .chunks_exact(format.bytes * format.channels)
                    .map(|frame| {
                        let sum: f32 = frame
                            .chunks_exact(format.bytes)
                            .map(|sample| format.sample(sample))
                            .sum();
                        sum / format.channels as f32
                    })
                    .collect();
                return Ok(Recording {
                    rate: format.rate,
                    samples,
                });
            }
            _ => {}
        }
        at = end + (size as usize & 1);
    }
    Err(invalid("there is no sound in it"))
}

/// Writes one channel as 16-bit WAV.
pub fn write_wav(rate: u32, samples: &[i16]) -> Vec<u8> {
    let size = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX - 36);
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + size).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    for field in [PCM, 1] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    for field in [2_u16, 16] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let samples = [0_i16, 16_384, -32_768, 1];
        let recording = read_wav(&write_wav(24_000, &samples)).expect("wav");
        assert_eq!(recording.rate, 24_000);
        assert_eq!(recording.samples[..3], [0.0, 0.5, -1.0]);
    }

    #[test]
    fn channels_are_mixed_and_broken_files_refused() {
        let mut stereo = write_wav(16_000, &[16_384, 0, -16_384, 0]);
        stereo[22] = 2;
        let recording = read_wav(&stereo).expect("wav");
        assert_eq!(recording.samples, [0.25, -0.25]);
        for length in 0..stereo.len() {
            let _ = read_wav(&stereo[..length]);
        }
        assert!(read_wav(b"RIFF....WAVE").is_err());
        stereo[22] = 0;
        assert!(read_wav(&stereo).is_err());
    }
}
