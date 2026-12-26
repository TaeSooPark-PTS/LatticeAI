//! Writes WAV files.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};

use lattice_pack_sdk::{ErrorCode, OutputFile, PackError, PackResult};
use serde::{Deserialize, Serialize};

use crate::work::{failed, Scratch};

/// How samples are stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleFormat {
    Pcm16,
    #[default]
    Pcm24,
    Float32,
}

impl SampleFormat {
    fn bytes(self) -> u16 {
        match self {
            Self::Pcm16 => 2,
            Self::Pcm24 => 3,
            Self::Float32 => 4,
        }
    }

    fn tag(self) -> u16 {
        match self {
            Self::Pcm16 | Self::Pcm24 => 1,
            Self::Float32 => 3,
        }
    }
}

/// A WAV file in the making.
#[derive(Debug)]
pub struct WavWriter {
    file: BufWriter<File>,
    scratch: Scratch,
    format: SampleFormat,
    data_bytes: u64,
}

impl WavWriter {
    pub fn create(channels: usize, rate: u32, format: SampleFormat) -> PackResult<Self> {
        let channels = u16::try_from(channels)
            .map_err(|_| PackError::unsupported("too many channels for a WAV file"))?;
        let frame = channels * format.bytes();
        let (scratch, file) = Scratch::create("wav")?;
        let mut header = Vec::with_capacity(44);
        header.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        header.extend_from_slice(&16_u32.to_le_bytes());
        header.extend_from_slice(&format.tag().to_le_bytes());
        header.extend_from_slice(&channels.to_le_bytes());
        header.extend_from_slice(&rate.to_le_bytes());
        header.extend_from_slice(&(rate * u32::from(frame)).to_le_bytes());
        header.extend_from_slice(&frame.to_le_bytes());
        header.extend_from_slice(&(format.bytes() * 8).to_le_bytes());
        header.extend_from_slice(b"data\0\0\0\0");
        let mut file = BufWriter::with_capacity(1 << 18, file);
        file.write_all(&header).map_err(|error| failed(&error))?;
        Ok(Self {
            file,
            scratch,
            format,
            data_bytes: 0,
        })
    }

    /// Appends interleaved samples. Integer formats clip at full scale.
    pub fn write(&mut self, samples: &[f32]) -> PackResult<()> {
        let result = samples.iter().try_for_each(|sample| match self.format {
            SampleFormat::Pcm16 => {
                let value = (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
                self.file.write_all(&value.to_le_bytes())
            }
            SampleFormat::Pcm24 => {
                let value = (sample * 8_388_608.0)
                    .round()
                    .clamp(-8_388_608.0, 8_388_607.0) as i32;
                self.file.write_all(&value.to_le_bytes()[..3])
            }
            SampleFormat::Float32 => self.file.write_all(&sample.to_le_bytes()),
        });
        self.data_bytes += samples.len() as u64 * u64::from(self.format.bytes());
        result.map_err(|error| failed(&error))
    }

    /// Fills in the sizes and hands the file over.
    pub fn finish(mut self, name: &str) -> PackResult<OutputFile> {
        let padding = self.data_bytes % 2;
        let sizes = u32::try_from(self.data_bytes)
            .ok()
            .zip(u32::try_from(self.data_bytes + padding + 36).ok());
        let Some((data, riff)) = sizes else {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "a WAV file holds at most 4 GiB",
            ));
        };
        let result = self
            .file
            .write_all(&[0][..padding as usize])
            .and_then(|()| self.file.seek(SeekFrom::Start(4)))
            .and_then(|_| self.file.write_all(&riff.to_le_bytes()))
            .and_then(|()| self.file.seek(SeekFrom::Start(40)))
            .and_then(|_| self.file.write_all(&data.to_le_bytes()))
            .and_then(|()| self.file.flush());
        result.map_err(|error| failed(&error))?;
        drop(self.file);
        self.scratch.deliver(name, "audio/wav")
    }
}
