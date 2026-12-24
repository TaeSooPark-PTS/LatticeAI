//! Decoded sound in a work file, so that hours of it need little memory.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};

use lattice_pack_sdk::PackResult;

use crate::work::{failed, Scratch};

/// Frames that streaming code handles at once.
pub const BLOCK: usize = 32_768;

const SAMPLE_BYTES: u64 = 4;

/// Interleaved 32-bit samples that can be read from any place.
#[derive(Debug)]
pub struct Pcm {
    file: File,
    _scratch: Scratch,
    raw: Vec<u8>,
    pub channels: usize,
    pub rate: u32,
    pub frames: u64,
}

impl Pcm {
    /// Fills `out` from the frame `start`. Places before the beginning or after the end are silent.
    pub fn read(&mut self, start: i64, out: &mut [f32]) -> PackResult<()> {
        let wanted = (out.len() / self.channels) as i64;
        let from = start.clamp(0, self.frames as i64);
        let to = start.saturating_add(wanted).clamp(from, self.frames as i64);
        out.fill(0.0);
        if from == to {
            return Ok(());
        }
        let bytes = (to - from) as usize * self.channels * SAMPLE_BYTES as usize;
        self.raw.resize(bytes, 0);
        self.file
            .seek(SeekFrom::Start(
                from as u64 * self.channels as u64 * SAMPLE_BYTES,
            ))
            .and_then(|_| self.file.read_exact(&mut self.raw))
            .map_err(|error| failed(&error))?;
        let skipped = (from - start) as usize * self.channels;
        for (sample, bytes) in out[skipped..].iter_mut().zip(self.raw.as_chunks::<4>().0) {
            *sample = f32::from_le_bytes(*bytes);
        }
        Ok(())
    }

    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.rate)
    }

    /// Writes samples that are already in memory.
    pub fn from_samples(samples: &[f32], channels: usize, rate: u32) -> PackResult<Self> {
        let mut writer = PcmWriter::create(channels, rate)?;
        writer.write(samples)?;
        writer.finish()
    }

    /// Everything at once, for short recordings.
    pub fn to_vec(&mut self) -> PackResult<Vec<f32>> {
        let mut samples = vec![0.0; self.frames as usize * self.channels];
        self.read(0, &mut samples)?;
        Ok(samples)
    }
}

/// Writes a [`Pcm`] from its beginning to its end.
#[derive(Debug)]
pub struct PcmWriter {
    file: BufWriter<File>,
    scratch: Scratch,
    channels: usize,
    rate: u32,
    samples: u64,
}

impl PcmWriter {
    pub fn create(channels: usize, rate: u32) -> PackResult<Self> {
        let (scratch, file) = Scratch::create("pcm")?;
        Ok(Self {
            file: BufWriter::with_capacity(1 << 18, file),
            scratch,
            channels,
            rate,
            samples: 0,
        })
    }

    /// Appends interleaved samples.
    pub fn write(&mut self, samples: &[f32]) -> PackResult<()> {
        for sample in samples {
            self.file
                .write_all(&sample.to_le_bytes())
                .map_err(|error| failed(&error))?;
        }
        self.samples += samples.len() as u64;
        Ok(())
    }

    pub fn frames(&self) -> u64 {
        self.samples / self.channels as u64
    }

    pub fn finish(self) -> PackResult<Pcm> {
        let frames = self.frames();
        let file = self
            .file
            .into_inner()
            .map_err(|error| failed(error.error()))?;
        Ok(Pcm {
            file,
            _scratch: self.scratch,
            raw: Vec::new(),
            channels: self.channels,
            rate: self.rate,
            frames,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_any_place_and_is_silent_outside() -> PackResult<()> {
        let samples: Vec<f32> = (0..20).map(|value| value as f32).collect();
        let mut pcm = Pcm::from_samples(&samples, 2, 48_000)?;
        assert_eq!(pcm.frames, 10);
        let mut out = [9.0; 6];
        pcm.read(-1, &mut out)?;
        assert_eq!(out, [0.0, 0.0, 0.0, 1.0, 2.0, 3.0]);
        pcm.read(9, &mut out)?;
        assert_eq!(out, [18.0, 19.0, 0.0, 0.0, 0.0, 0.0]);
        pcm.read(50, &mut out)?;
        assert_eq!(out, [0.0; 6]);
        assert_eq!(pcm.to_vec()?, samples);
        Ok(())
    }
}
