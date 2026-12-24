//! Decodes the sound of a recording or a video. The file itself is never changed.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};

use lattice_pack_sdk::{Blob, ErrorCode, Host, PackError, PackResult, MAX_BLOB_READ};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::pcm::{Pcm, PcmWriter};
use crate::work::{checkpoint, failed, Scratch};

/// Media types that [`decode`] reads.
pub const MEDIA_TYPES: [&str; 2] = ["audio/*", "video/*"];

const MAX_HOURS: u64 = 12;
const MAX_CHANNELS: usize = 8;
const PACKETS_PER_CHECK: u32 = 256;

/// Bytes of a blob as a file that is open for reading.
///
/// The application may offer the file itself. Otherwise the bytes are copied to the work folder.
pub fn open(host: &dyn Host, blob: &Blob) -> PackResult<(File, Option<Scratch>)> {
    if let Some(path) = &blob.path {
        let file = File::open(path)
            .map_err(|error| PackError::internal(format!("`{}`: {error}", blob.name)))?;
        return Ok((file, None));
    }
    let (scratch, mut file) = Scratch::create("input")?;
    let mut offset = 0;
    while offset < blob.size {
        checkpoint(host)?;
        let part = host.blob_read(blob.id, offset, MAX_BLOB_READ)?;
        if part.is_empty() {
            return Err(PackError::internal(format!("`{}` ended early", blob.name)));
        }
        file.write_all(&part).map_err(|error| failed(&error))?;
        offset += part.len() as u64;
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|error| failed(&error))?;
    Ok((file, Some(scratch)))
}

/// Decodes the first sound track of a file.
pub fn decode(host: &dyn Host, blob: &Blob) -> PackResult<Pcm> {
    let (file, _copy) = open(host, blob)?;
    decode_file(host, &blob.name, file)
}

/// Decodes a file that is open already. The name helps to recognize it.
pub fn decode_file(host: &dyn Host, name: &str, file: File) -> PackResult<Pcm> {
    let bad = |detail: &dyn std::fmt::Display| {
        PackError::invalid(format!("`{name}` cannot be read: {detail}"))
    };
    let mut hint = Hint::new();
    if let Some((_, extension)) = name.rsplit_once('.') {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            MediaSourceStream::new(Box::new(file), Default::default()),
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| bad(&error))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| bad(&"it has no sound"))?;
    let track_id = track.id;
    let parameters = track
        .codec_params
        .as_ref()
        .and_then(|parameters| parameters.audio())
        .ok_or_else(|| bad(&"its sound has an unknown format"))?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&parameters, &AudioDecoderOptions::default())
        .map_err(|error| PackError::unsupported(format!("`{name}`: {error}")))?;
    let mut writer: Option<(PcmWriter, u32, usize)> = None;
    let mut samples: Vec<f32> = Vec::new();
    let mut packets = 0_u32;
    loop {
        packets = packets.wrapping_add(1);
        if packets.is_multiple_of(PACKETS_PER_CHECK) {
            checkpoint(host)?;
        }
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(DecodeError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break
            }
            Err(error) => return Err(bad(&error)),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                let rate = buffer.spec().rate();
                let channels = buffer.spec().channels().count();
                if rate == 0 || channels == 0 || channels > MAX_CHANNELS {
                    return Err(bad(&format!("{channels} channels at {rate} Hz")));
                }
                buffer.copy_to_vec_interleaved(&mut samples);
                let (writer, first_rate, first_channels) = match &mut writer {
                    Some(writer) => writer,
                    None => writer.insert((PcmWriter::create(channels, rate)?, rate, channels)),
                };
                if (rate, channels) != (*first_rate, *first_channels) {
                    return Err(bad(&"its sound changes format in the middle"));
                }
                writer.write(&samples)?;
                if writer.frames() > u64::from(rate) * 3_600 * MAX_HOURS {
                    return Err(PackError::new(
                        ErrorCode::LimitExceeded,
                        format!("`{name}` is longer than {MAX_HOURS} hours"),
                    ));
                }
            }
            Err(DecodeError::DecodeError(_)) => {
                // WHY: a damaged packet becomes silence of the same length, so later times stay right.
                if let Some((writer, _, _)) = &mut writer {
                    samples.fill(0.0);
                    writer.write(&samples)?;
                }
            }
            Err(error) => return Err(bad(&error)),
        }
    }
    let (writer, _, _) = writer.ok_or_else(|| bad(&"it holds no sound"))?;
    if writer.frames() == 0 {
        return Err(bad(&"it holds no sound"));
    }
    writer.finish()
}
