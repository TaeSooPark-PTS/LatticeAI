use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use super::Synthesizer;
use crate::audio::{
    frame_samples, pcm_ring, AudioEpoch, PcmWriter, PlaybackMeter, Player, Resampler, REMEMBERED,
};
use crate::runtime::spawn_worker;

/// Sentences that may wait to be spoken.
const QUEUE: usize = 200;
/// Sound that is ready ahead of the listener, 500 ms.
const RING_FRAMES: usize = 50;
/// The wait for room in the ring.
const FULL_WAIT: Duration = Duration::from_millis(5);
/// How long a device callback that was already running may still report what it played.
const SETTLE: Duration = Duration::from_millis(25);
/// Decides whether text may still reach the listener.
///
/// It is asked once for each 10 ms of sound, at the moment when that sound is handed over, so
/// that nothing more leaves after an access was taken away.
pub trait PublicationGate: Send + Sync {
    /// Runs `publish` when it is allowed, and otherwise says why it is not.
    fn publish(&self, publish: &mut dyn FnMut()) -> Result<(), String>;
}

/// One sentence that passed its check, with what it needs to be read.
pub struct Voice {
    pub id: String,
    pub text: String,
    pub language: String,
    pub gate: Arc<dyn PublicationGate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disclosure {
    /// None of it was heard.
    Withheld,
    /// Some or all of it was heard, which cannot be undone.
    DisclosedIrrevocable,
}

/// How much of one sentence was heard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechReceipt {
    pub id: String,
    pub disclosure: Disclosure,
    pub heard_ms: u64,
    /// The length of the whole sentence, once it is known.
    pub total_ms: Option<u64>,
}

/// What was heard of the sentences that were cut off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpokenReport {
    pub reason: String,
    pub audio_epoch: u64,
    pub receipts: Vec<SpeechReceipt>,
}

struct Entry {
    mark: u32,
    epoch: u64,
    id: String,
    total: Option<u64>,
    finished: bool,
}

struct Job {
    mark: u32,
    epoch: u64,
    voice: Voice,
}

struct Shared {
    epoch: AudioEpoch,
    entries: Mutex<VecDeque<Entry>>,
    stopping: AtomicBool,
    refused: Mutex<Option<String>>,
}

impl Shared {
    fn valid(&self, epoch: u64) -> bool {
        !self.stopping.load(Ordering::SeqCst) && self.epoch.current() == epoch
    }

    fn update(&self, mark: u32, change: impl FnOnce(&mut Entry)) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entries.iter_mut().find(|entry| entry.mark == mark) {
            change(entry);
        }
    }
}

/// Speaks sentences in order on its own thread.
pub struct Narrator {
    shared: Arc<Shared>,
    meter: Arc<PlaybackMeter>,
    rate: u32,
    next: u32,
    jobs: Option<mpsc::SyncSender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Narrator {
    /// Starts the thread. The returned player belongs to the output device, which runs at
    /// `rate`.
    pub fn start(
        synthesizer: Box<dyn Synthesizer>,
        epoch: AudioEpoch,
        rate: u32,
    ) -> HarnessResult<(Self, Player)> {
        let (writer, reader) = pcm_ring(RING_FRAMES, frame_samples(rate));
        let player = Player::new(reader, epoch.clone(), rate);
        let shared = Arc::new(Shared {
            epoch,
            entries: Mutex::default(),
            stopping: AtomicBool::new(false),
            refused: Mutex::default(),
        });
        let (jobs, queue) = mpsc::sync_channel(QUEUE);
        let work = Work {
            shared: shared.clone(),
            synthesizer,
            writer,
            rate,
        };
        let thread = spawn_worker("lattice-speak", move || work.run(&queue))
            .map_err(|error| HarnessError::internal(format!("speaking thread: {error}")))?;
        let narrator = Self {
            shared,
            meter: player.meter(),
            rate,
            next: 1,
            jobs: Some(jobs),
            thread: Some(thread),
        };
        Ok((narrator, player))
    }

    /// Queues one sentence. Sound from before the current generation is never revived: the
    /// sentence is spoken only while nothing interrupts.
    pub fn say(&mut self, voice: Voice) -> HarnessResult<()> {
        let mark = self.next;
        let epoch = self.shared.epoch.current();
        let entry = Entry {
            mark,
            epoch,
            id: voice.id.clone(),
            total: None,
            finished: false,
        };
        let job = Job { mark, epoch, voice };
        {
            let mut entries = self
                .shared
                .entries
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if entries.len() >= REMEMBERED {
                entries.pop_front();
            }
            entries.push_back(entry);
        }
        let sent = self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.try_send(job).is_ok());
        if !sent {
            self.shared
                .entries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|entry| entry.mark != mark);
            return Err(HarnessError::invalid(
                "too many sentences wait to be spoken",
            ));
        }
        self.next = self.next.wrapping_add(1).max(1);
        Ok(())
    }

    /// True while something is left to say or to hear.
    pub fn busy(&self) -> bool {
        let entries = self
            .shared
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        entries.back().is_some_and(|last| {
            let heard = u64::from(self.meter.heard(last.mark));
            let complete = last.finished && last.total.is_none_or(|total| heard >= total);
            !complete && last.epoch == self.shared.epoch.current()
        })
    }

    /// Why the gate refused a sentence, once.
    pub fn refusal(&self) -> Option<String> {
        self.shared
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Silences everything at once and says what had been heard. The sound stops before this
    /// returns.
    pub fn revoke(&mut self, reason: &str) -> SpokenReport {
        self.shared.epoch.advance();
        self.report(reason)
    }

    /// Takes the sentences that were heard to their end.
    pub fn finished(&mut self) -> Vec<SpeechReceipt> {
        self.take(|entry, heard| entry.finished && entry.total.is_some_and(|total| heard >= total))
    }

    /// Says what was heard of the sentences that an interruption cut off, and forgets them.
    pub fn report(&mut self, reason: &str) -> SpokenReport {
        std::thread::sleep(SETTLE);
        let current = self.shared.epoch.current();
        SpokenReport {
            reason: reason.to_owned(),
            audio_epoch: current,
            receipts: self.take(|entry, _| entry.epoch != current),
        }
    }

    fn take(&self, wanted: impl Fn(&Entry, u64) -> bool) -> Vec<SpeechReceipt> {
        let milliseconds = |samples: u64| samples * 1_000 / u64::from(self.rate.max(1));
        let mut receipts = Vec::new();
        self.shared
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|entry| {
                let heard = u64::from(self.meter.heard(entry.mark));
                if !wanted(entry, heard) {
                    return true;
                }
                receipts.push(SpeechReceipt {
                    id: entry.id.clone(),
                    disclosure: if heard > 0 {
                        Disclosure::DisclosedIrrevocable
                    } else {
                        Disclosure::Withheld
                    },
                    heard_ms: milliseconds(heard),
                    total_ms: entry.total.map(milliseconds),
                });
                false
            });
        receipts
    }
}

impl Drop for Narrator {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.shared.epoch.advance();
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Work {
    shared: Arc<Shared>,
    synthesizer: Box<dyn Synthesizer>,
    writer: PcmWriter,
    rate: u32,
}

impl Work {
    fn run(mut self, queue: &mpsc::Receiver<Job>) {
        while let Ok(job) = queue.recv() {
            if let Err(reason) = self.speak(&job) {
                self.shared.epoch.advance();
                *self
                    .shared
                    .refused
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(reason);
            }
            self.shared.update(job.mark, |entry| {
                entry.finished = true;
            });
        }
    }

    fn speak(&mut self, job: &Job) -> Result<(), String> {
        if !self.shared.valid(job.epoch) {
            return Ok(());
        }
        job.voice.gate.publish(&mut || {})?;
        let shared = self.shared.clone();
        let cancelled = move || !shared.valid(job.epoch);
        let sound = self
            .synthesizer
            .synthesize(&job.voice.text, &job.voice.language, &cancelled)
            .map_err(|error| error.to_string())?;
        let Some(sound) = sound else {
            return Ok(());
        };
        let samples = self.for_device(&sound, self.synthesizer.rate());
        self.shared.update(job.mark, |entry| {
            entry.total = Some(samples.len() as u64);
        });
        for frame in samples.chunks(self.writer.frame_samples().max(1)) {
            while self.writer.queued() >= self.writer.capacity() {
                if cancelled() {
                    return Ok(());
                }
                std::thread::park_timeout(FULL_WAIT);
            }
            if cancelled() {
                return Ok(());
            }
            let writer = &mut self.writer;
            job.voice.gate.publish(&mut || {
                let _ = writer.push(job.epoch, job.mark, frame);
            })?;
        }
        Ok(())
    }

    fn for_device(&self, sound: &[f32], from: u32) -> Vec<i16> {
        let whole = |sample: f32| (sample.clamp(-1.0, 1.0) * 32_767.0) as i16;
        if from == self.rate {
            return sound.iter().copied().map(whole).collect();
        }
        let mut samples =
            Vec::with_capacity(sound.len() * self.rate as usize / from.max(1) as usize + 1);
        Resampler::new(from, self.rate)
            .feed(sound.iter().copied(), |sample| samples.push(whole(sample)));
        samples
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    const RATE: u32 = 16_000;

    /// Gives a tenth of a second of sound for each letter.
    struct Plain;

    impl Synthesizer for Plain {
        fn rate(&self) -> u32 {
            RATE
        }

        fn synthesize(
            &mut self,
            text: &str,
            _: &str,
            cancelled: &dyn Fn() -> bool,
        ) -> HarnessResult<Option<Vec<f32>>> {
            if text == "?" {
                return Err(HarnessError::internal("no voice"));
            }
            Ok((!cancelled()).then(|| vec![0.5; text.len() * 1_600]))
        }
    }

    #[derive(Default)]
    struct Door(AtomicBool);

    impl PublicationGate for Door {
        fn publish(&self, publish: &mut dyn FnMut()) -> Result<(), String> {
            if self.0.load(Ordering::SeqCst) {
                return Err("scope_revoked".into());
            }
            publish();
            Ok(())
        }
    }

    fn voice(id: &str, text: &str, gate: &Arc<Door>) -> Voice {
        Voice {
            id: id.into(),
            text: text.into(),
            language: "en".into(),
            gate: gate.clone(),
        }
    }

    /// Plays without a clock until `samples` were heard.
    fn hear(player: &mut Player, samples: usize) -> usize {
        let mut out = [0_i16; 160];
        let mut heard = 0;
        let begun = Instant::now();
        while heard < samples && begun.elapsed() < Duration::from_secs(10) {
            player.fill(&mut out);
            heard += out.iter().filter(|sample| **sample != 0).count();
            std::thread::sleep(Duration::from_micros(300));
        }
        heard
    }

    #[test]
    fn sentences_are_spoken_whole_and_in_order() {
        let gate = Arc::new(Door::default());
        let (mut narrator, mut player) =
            Narrator::start(Box::new(Plain), AudioEpoch::new(), RATE).expect("narrator");
        assert!(!narrator.busy());
        narrator.say(voice("a", "abc", &gate)).expect("say");
        narrator.say(voice("b", "ab", &gate)).expect("say");
        assert!(narrator.busy());
        assert_eq!(hear(&mut player, 5 * 1_600), 5 * 1_600);
        assert!(!narrator.busy());
        let receipts = narrator.finished();
        let heard: Vec<_> = receipts
            .iter()
            .map(|receipt| (receipt.id.as_str(), receipt.heard_ms, receipt.total_ms))
            .collect();
        assert_eq!(heard, [("a", 300, Some(300)), ("b", 200, Some(200))]);
        assert!(narrator.finished().is_empty());
    }

    #[test]
    fn a_revocation_silences_the_rest_and_owns_up_to_what_was_heard() {
        let gate = Arc::new(Door::default());
        let (mut narrator, mut player) =
            Narrator::start(Box::new(Plain), AudioEpoch::new(), RATE).expect("narrator");
        for id in ["a", "b", "c"] {
            narrator.say(voice(id, "abcde", &gate)).expect("say");
        }
        hear(&mut player, 7 * 1_600);
        gate.0.store(true, Ordering::SeqCst);
        let report = narrator.revoke("scope_revoked");
        let mut out = [1_i16; 1_600];
        player.fill(&mut out);
        assert!(out[40..].iter().all(|sample| *sample == 0));
        let found: Vec<_> = report
            .receipts
            .iter()
            .map(|receipt| (receipt.disclosure, receipt.heard_ms))
            .collect();
        assert_eq!(
            found,
            [
                (Disclosure::DisclosedIrrevocable, 500),
                (Disclosure::DisclosedIrrevocable, 200),
                (Disclosure::Withheld, 0),
            ]
        );
        narrator.say(voice("d", "a", &gate)).expect("say");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(narrator.refusal().as_deref(), Some("scope_revoked"));
        player.fill(&mut out);
        assert!(out.iter().all(|sample| *sample == 0));
    }

    #[test]
    fn a_closed_gate_stops_the_voice_without_being_told() {
        let gate = Arc::new(Door::default());
        let (mut narrator, mut player) =
            Narrator::start(Box::new(Plain), AudioEpoch::new(), RATE).expect("narrator");
        narrator
            .say(voice("a", &"a".repeat(100), &gate))
            .expect("say");
        hear(&mut player, 1_600);
        gate.0.store(true, Ordering::SeqCst);
        let mut out = [0_i16; 160];
        let begun = Instant::now();
        while narrator.refusal().is_none() && begun.elapsed() < Duration::from_secs(5) {
            player.fill(&mut out);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(begun.elapsed() < Duration::from_secs(5));
        player.fill(&mut out);
        player.fill(&mut out);
        assert!(out.iter().all(|sample| *sample == 0));
    }

    #[test]
    fn a_failed_voice_is_reported_and_the_queue_has_an_end() {
        let gate = Arc::new(Door::default());
        let (mut narrator, _player) =
            Narrator::start(Box::new(Plain), AudioEpoch::new(), RATE).expect("narrator");
        narrator.say(voice("a", "?", &gate)).expect("say");
        std::thread::sleep(Duration::from_millis(50));
        assert!(narrator
            .refusal()
            .is_some_and(|reason| reason.contains("no voice")));
        let long = "a".repeat(100);
        let accepted = (0..400)
            .take_while(|_| narrator.say(voice("b", &long, &gate)).is_ok())
            .count();
        assert!((QUEUE..=QUEUE + 1).contains(&accepted), "{accepted}");
    }
}
