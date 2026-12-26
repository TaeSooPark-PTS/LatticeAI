//! Sound on its way in and out: lock-free rings, and the generation that makes queued sound void.

mod epoch;
mod player;
mod resample;
mod ring;
mod wav;

pub use epoch::AudioEpoch;
pub use player::{PlaybackMeter, Player, REMEMBERED};
pub use resample::{resample, Resampler};
pub use ring::{pcm_ring, PcmReader, PcmWriter, PushError};
pub use wav::{read_wav, write_wav, Recording};

/// The rate that every speech model here listens at.
pub const SPEECH_RATE: u32 = 16_000;
/// The length of one ring frame.
pub const FRAME_MS: u32 = 10;
/// Samples in one ring frame at [`SPEECH_RATE`].
pub const SPEECH_FRAME: usize = frame_samples(SPEECH_RATE);

/// Samples in one ring frame at `rate`.
pub const fn frame_samples(rate: u32) -> usize {
    (rate * FRAME_MS / 1_000) as usize
}
