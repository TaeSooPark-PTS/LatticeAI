use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::epoch::AudioEpoch;
use super::ring::PcmReader;

/// How long a cut takes to reach silence, so that it does not click: 1/400 s.
const FADE_DIVISOR: u32 = 400;

/// How many utterances back the meter remembers.
pub const REMEMBERED: usize = 256;

#[derive(Debug)]
struct History(Box<[AtomicU64]>);

impl Default for History {
    fn default() -> Self {
        Self((0..REMEMBERED).map(|_| AtomicU64::new(0)).collect())
    }
}

fn unpack(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

/// What the listener has heard, readable from any thread.
#[derive(Debug, Default)]
pub struct PlaybackMeter {
    played: AtomicU64,
    /// The utterance in the upper half, its samples in the lower.
    position: AtomicU64,
    /// The same pair for the last utterances, each at its number modulo the length.
    history: History,
    voided: AtomicU64,
    gaps: AtomicU64,
}

impl PlaybackMeter {
    /// Samples of speech handed to the device since the start.
    pub fn played(&self) -> u64 {
        self.played.load(Ordering::Acquire)
    }

    /// The utterance that sounded last, and how many of its samples were handed over.
    pub fn position(&self) -> (u32, u32) {
        unpack(self.position.load(Ordering::Acquire))
    }

    /// How many samples of the utterance `mark` were handed over. Only the last
    /// [`REMEMBERED`] utterances are known.
    pub fn heard(&self, mark: u32) -> u32 {
        self.history
            .0
            .get(mark as usize % REMEMBERED)
            .map(|cell| unpack(cell.load(Ordering::Acquire)))
            .filter(|(last, _)| *last == mark)
            .map_or(0, |(_, heard)| heard)
    }

    fn advance(&self, mark: u32, samples: usize) {
        let samples = u32::try_from(samples).unwrap_or(u32::MAX);
        let (last, heard) = self.position();
        let heard = if last == mark {
            heard.saturating_add(samples)
        } else {
            samples
        };
        let packed = u64::from(mark) << 32 | u64::from(heard);
        if let Some(cell) = self.history.0.get(mark as usize % REMEMBERED) {
            cell.store(packed, Ordering::Release);
        }
        self.position.store(packed, Ordering::Release);
        self.played.fetch_add(u64::from(samples), Ordering::Release);
    }

    /// Frames thrown away because their generation had passed.
    pub fn voided(&self) -> u64 {
        self.voided.load(Ordering::Relaxed)
    }

    /// Times that the queue ran dry in the middle of speech.
    pub fn gaps(&self) -> u64 {
        self.gaps.load(Ordering::Relaxed)
    }
}

/// The reading end of the output ring, called by the audio device.
///
/// [`Player::fill`] never allocates, locks or waits, so it may run on a real-time thread.
#[derive(Debug)]
pub struct Player {
    ring: PcmReader,
    epoch: AudioEpoch,
    meter: Arc<PlaybackMeter>,
    offset: usize,
    last: i16,
    fade_length: u32,
    fade_left: u32,
    fade_from: i16,
    /// Samples until the sound is at its full level again after a pause.
    rise_left: u32,
}

impl Player {
    pub fn new(ring: PcmReader, epoch: AudioEpoch, rate: u32) -> Self {
        Self {
            ring,
            epoch,
            meter: Arc::default(),
            offset: 0,
            last: 0,
            fade_length: (rate / FADE_DIVISOR).max(1),
            fade_left: 0,
            fade_from: 0,
            rise_left: 0,
        }
    }

    pub fn meter(&self) -> Arc<PlaybackMeter> {
        self.meter.clone()
    }

    /// Writes the next samples for the device. Sound of an earlier generation is dropped.
    /// While the epoch is paused nothing is taken from the queue.
    pub fn fill(&mut self, out: &mut [i16]) {
        if self.epoch.paused() {
            self.fade(out);
            self.rise_left = self.fade_length;
            return;
        }
        let mut done = 0;
        while let Some(rest) = out.get_mut(done..).filter(|rest| !rest.is_empty()) {
            let copied = self.copy(rest);
            if copied == 0 {
                self.fade(rest);
                return;
            }
            done += copied;
        }
    }

    /// Copies from the oldest valid frame. Zero means that there is none.
    fn copy(&mut self, out: &mut [i16]) -> usize {
        let current = self.epoch.current();
        loop {
            let Some(front) = self.ring.front() else {
                if self.last != 0 {
                    self.meter.gaps.fetch_add(1, Ordering::Relaxed);
                }
                return 0;
            };
            if front.epoch != current {
                self.ring.advance();
                self.offset = 0;
                self.meter.voided.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let length = front.len();
            let count = length.saturating_sub(self.offset).min(out.len());
            if count == 0 {
                self.ring.advance();
                self.offset = 0;
                continue;
            }
            for (index, cell) in out.iter_mut().enumerate().take(count) {
                *cell = front.sample(self.offset + index).unwrap_or(0);
            }
            self.meter.advance(front.mark, count);
            for cell in out.iter_mut().take(count) {
                if self.rise_left == 0 {
                    break;
                }
                let level = i64::from(self.fade_length - self.rise_left);
                let scaled = i64::from(*cell) * level / i64::from(self.fade_length);
                *cell = i16::try_from(scaled).unwrap_or(0);
                self.rise_left -= 1;
            }
            self.last = out.get(count - 1).copied().unwrap_or(0);
            self.fade_left = 0;
            self.offset += count;
            if self.offset >= length {
                self.ring.advance();
                self.offset = 0;
            }
            return count;
        }
    }

    fn fade(&mut self, out: &mut [i16]) {
        if self.last != 0 {
            self.fade_from = self.last;
            self.fade_left = self.fade_length;
            self.last = 0;
        }
        for cell in out {
            self.fade_left = self.fade_left.saturating_sub(1);
            let scaled =
                i64::from(self.fade_from) * i64::from(self.fade_left) / i64::from(self.fade_length);
            *cell = i16::try_from(scaled).unwrap_or(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{frame_samples, pcm_ring};
    use super::*;

    const RATE: u32 = 48_000;

    #[test]
    fn sound_of_an_earlier_generation_is_never_heard() {
        let (mut writer, reader) = pcm_ring(50, frame_samples(RATE));
        let epoch = AudioEpoch::new();
        let mut player = Player::new(reader, epoch.clone(), RATE);
        for _ in 0..50 {
            writer.push(0, 1, &[9_000; 480]).expect("push");
        }
        let mut out = vec![0_i16; 480];
        player.fill(&mut out);
        assert!(out.iter().all(|sample| *sample == 9_000));
        epoch.advance();
        player.fill(&mut out);
        let fade = (RATE / FADE_DIVISOR) as usize;
        assert!(out[..fade].windows(2).all(|pair| pair[0] >= pair[1]));
        assert!(out[fade..].iter().all(|sample| *sample == 0));
        assert_eq!(player.meter().voided(), 49);
        assert_eq!(player.meter().position(), (1, 480));
        writer.push(1, 2, &[5; 480]).expect("push");
        player.fill(&mut out);
        assert_eq!(out, vec![5; 480]);
        assert_eq!(player.meter().position(), (2, 480));
        let heard = [1, 2, 3, 257].map(|mark| player.meter().heard(mark));
        assert_eq!(heard, [480, 480, 0, 0]);
    }

    #[test]
    fn a_pause_is_silent_and_loses_nothing() {
        let (mut writer, reader) = pcm_ring(8, 480);
        let epoch = AudioEpoch::new();
        let mut player = Player::new(reader, epoch.clone(), RATE);
        for _ in 0..3 {
            writer.push(0, 1, &[9_000; 480]).expect("push");
        }
        let mut out = vec![0_i16; 480];
        player.fill(&mut out);
        epoch.pause(true);
        let fade = (RATE / FADE_DIVISOR) as usize;
        player.fill(&mut out);
        assert!(out[fade..].iter().all(|sample| *sample == 0));
        player.fill(&mut out);
        assert!(out.iter().all(|sample| *sample == 0));
        assert_eq!(player.meter().position(), (1, 480));
        epoch.pause(false);
        player.fill(&mut out);
        assert!(out[..fade].windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(out[fade..].iter().all(|sample| *sample == 9_000));
        assert_eq!(player.meter().position(), (1, 960));
        assert_eq!((player.meter().voided(), player.meter().gaps()), (0, 0));
    }

    #[test]
    fn any_device_buffer_size_gets_every_sample_once() {
        let (mut writer, reader) = pcm_ring(8, 10);
        let mut player = Player::new(reader, AudioEpoch::new(), RATE);
        for frame in 0..6_i16 {
            let samples: Vec<i16> = (0..10).map(|index| frame * 10 + index + 1).collect();
            writer.push(0, 0, &samples).expect("push");
        }
        let mut heard = Vec::new();
        for size in [7_usize, 13, 1, 24, 15] {
            let mut out = vec![0_i16; size];
            player.fill(&mut out);
            heard.extend(out);
        }
        assert_eq!(heard, (1..=60).collect::<Vec<i16>>());
        assert_eq!(player.meter().played(), 60);
    }

    #[test]
    fn a_dry_queue_is_counted_and_silent() {
        let (mut writer, reader) = pcm_ring(2, 4);
        let mut player = Player::new(reader, AudioEpoch::new(), 400);
        writer.push(0, 0, &[8; 4]).expect("push");
        let mut out = [1_i16; 8];
        player.fill(&mut out);
        assert_eq!(out, [8, 8, 8, 8, 0, 0, 0, 0]);
        player.fill(&mut out);
        assert_eq!(out, [0; 8]);
        assert_eq!(player.meter().gaps(), 1);
    }
}
