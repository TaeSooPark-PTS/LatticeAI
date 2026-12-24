use std::sync::atomic::{AtomicI16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

/// One frame of sound with the generation and the utterance it belongs to.
#[derive(Debug)]
struct Slot {
    epoch: AtomicU64,
    mark: AtomicU32,
    length: AtomicUsize,
    samples: Box<[AtomicI16]>,
}

#[derive(Debug)]
struct Shared {
    slots: Box<[Slot]>,
    written: AtomicUsize,
    read: AtomicUsize,
}

/// Why a frame was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushError {
    /// The reader has not caught up. Nothing was queued.
    Full,
    /// The frame holds more samples than a slot.
    TooLong,
}

/// The only end that may add frames.
#[derive(Debug)]
pub struct PcmWriter(Arc<Shared>);

/// The only end that may take frames.
#[derive(Debug)]
pub struct PcmReader(Arc<Shared>);

/// Creates a ring of `frames` slots of `frame_samples` samples. All memory is taken here:
/// neither end allocates, locks or waits afterwards.
pub fn pcm_ring(frames: usize, frame_samples: usize) -> (PcmWriter, PcmReader) {
    let slots = (0..frames.max(1))
        .map(|_| Slot {
            epoch: AtomicU64::new(0),
            mark: AtomicU32::new(0),
            length: AtomicUsize::new(0),
            samples: (0..frame_samples).map(|_| AtomicI16::new(0)).collect(),
        })
        .collect();
    let shared = Arc::new(Shared {
        slots,
        written: AtomicUsize::new(0),
        read: AtomicUsize::new(0),
    });
    (PcmWriter(shared.clone()), PcmReader(shared))
}

impl Shared {
    fn queued(&self) -> usize {
        let read = self.read.load(Ordering::Acquire);
        self.written.load(Ordering::Acquire).wrapping_sub(read)
    }

    fn slot(&self, position: usize) -> Option<&Slot> {
        self.slots.get(position % self.slots.len())
    }
}

impl PcmWriter {
    /// Queues one frame for the generation `epoch`. `mark` names the utterance it belongs to.
    pub fn push(&mut self, epoch: u64, mark: u32, samples: &[i16]) -> Result<(), PushError> {
        let written = self.0.written.load(Ordering::Relaxed);
        if self.0.queued() >= self.0.slots.len() {
            return Err(PushError::Full);
        }
        let slot = self.0.slot(written).ok_or(PushError::Full)?;
        if samples.len() > slot.samples.len() {
            return Err(PushError::TooLong);
        }
        for (cell, sample) in slot.samples.iter().zip(samples) {
            cell.store(*sample, Ordering::Relaxed);
        }
        slot.length.store(samples.len(), Ordering::Relaxed);
        slot.epoch.store(epoch, Ordering::Relaxed);
        slot.mark.store(mark, Ordering::Relaxed);
        self.0
            .written
            .store(written.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    pub fn queued(&self) -> usize {
        self.0.queued()
    }

    pub fn capacity(&self) -> usize {
        self.0.slots.len()
    }

    /// Samples in one frame.
    pub fn frame_samples(&self) -> usize {
        self.0.slots.first().map_or(0, |slot| slot.samples.len())
    }
}

/// The oldest queued frame, still in the ring.
#[derive(Debug, Clone, Copy)]
pub struct Front<'a> {
    pub epoch: u64,
    pub mark: u32,
    samples: &'a [AtomicI16],
}

impl Front<'_> {
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn sample(&self, index: usize) -> Option<i16> {
        self.samples
            .get(index)
            .map(|cell| cell.load(Ordering::Relaxed))
    }
}

impl PcmReader {
    pub fn queued(&self) -> usize {
        self.0.queued()
    }

    /// Looks at the oldest frame without taking it.
    pub fn front(&self) -> Option<Front<'_>> {
        if self.0.queued() == 0 {
            return None;
        }
        let slot = self.0.slot(self.0.read.load(Ordering::Relaxed))?;
        let length = slot.length.load(Ordering::Relaxed);
        Some(Front {
            epoch: slot.epoch.load(Ordering::Relaxed),
            mark: slot.mark.load(Ordering::Relaxed),
            samples: slot.samples.get(..length)?,
        })
    }

    /// Gives the oldest frame's slot back to the writer.
    pub fn advance(&mut self) {
        if self.0.queued() > 0 {
            let read = self.0.read.load(Ordering::Relaxed);
            self.0.read.store(read.wrapping_add(1), Ordering::Release);
        }
    }

    /// Takes the oldest frame into `out` and returns its generation and length.
    pub fn pop(&mut self, out: &mut [i16]) -> Option<(u64, usize)> {
        let front = self.front()?;
        let taken = (front.epoch, front.len().min(out.len()));
        for (index, cell) in out.iter_mut().enumerate().take(taken.1) {
            *cell = front.sample(index).unwrap_or(0);
        }
        self.advance();
        Some(taken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_out_in_order_with_their_labels() {
        let (mut writer, mut reader) = pcm_ring(2, 4);
        writer.push(7, 1, &[1, 2, 3, 4]).expect("push");
        writer.push(8, 2, &[5]).expect("push");
        assert_eq!(writer.push(8, 2, &[6]), Err(PushError::Full));
        let mut out = [0_i16; 4];
        assert_eq!(reader.front().map(|front| front.mark), Some(1));
        assert_eq!(reader.pop(&mut out), Some((7, 4)));
        assert_eq!(out, [1, 2, 3, 4]);
        assert_eq!(reader.pop(&mut out), Some((8, 1)));
        assert_eq!(reader.pop(&mut out), None);
        assert_eq!(writer.push(9, 3, &[0; 5]), Err(PushError::TooLong));
    }

    #[test]
    fn two_threads_pass_every_sample() {
        let (mut writer, mut reader) = pcm_ring(8, 16);
        let total = 20_000_u32;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                for index in 0..total {
                    let value = (index % 30_000) as i16;
                    while writer.push(u64::from(index), 0, &[value; 16]).is_err() {
                        std::thread::yield_now();
                    }
                }
            });
            let mut out = [0_i16; 16];
            for index in 0..total {
                let (epoch, length) = loop {
                    match reader.pop(&mut out) {
                        Some(frame) => break frame,
                        None => std::thread::yield_now(),
                    }
                };
                assert_eq!((epoch, length), (u64::from(index), 16));
                assert_eq!(out, [(index % 30_000) as i16; 16]);
            }
        });
    }
}
