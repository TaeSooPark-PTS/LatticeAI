use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lattice_harness_api::{HarnessError, HarnessResult};

use super::engines::SpeechEngines;
use super::outbox::Outbox;
use super::pool::{Lease, Pool, Slot};
use super::wire::{pack, Event, Notice, Speak};
use crate::audio::{frame_samples, AudioEpoch, Player, FRAME_MS};
use crate::runtime::{spawn_realtime, spawn_worker};
use crate::tts::{
    language_of, sentences, Narrator, PublicationGate, SpokenReport, Synthesizer, Voice,
};

/// Revoked grants that are remembered.
const MAX_REVOKED: usize = 4_096;
const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

pub(super) type Synthesizers = Pool<Box<dyn Synthesizer>>;

#[derive(Default)]
struct Closed {
    names: HashSet<String>,
    order: VecDeque<String>,
}

/// Which grants no longer stand.
#[derive(Clone, Default)]
pub(super) struct Grants(Arc<Mutex<Closed>>);

impl Grants {
    pub fn revoke(&self, grant: &str) {
        let mut closed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if closed.names.insert(grant.to_owned()) {
            closed.order.push_back(grant.to_owned());
        }
        if closed.order.len() > MAX_REVOKED {
            if let Some(oldest) = closed.order.pop_front() {
                closed.names.remove(&oldest);
            }
        }
    }
}

struct Grant {
    name: String,
    grants: Grants,
}

impl PublicationGate for Grant {
    fn publish(&self, publish: &mut dyn FnMut()) -> Result<(), String> {
        let closed = self.grants.0.lock().unwrap_or_else(PoisonError::into_inner);
        if closed.names.contains(&self.name) {
            return Err("grant_revoked".into());
        }
        publish();
        Ok(())
    }
}

/// Opens the model when the first sentence needs it, on the speaking thread.
struct Lazy {
    slot: Slot,
    engines: Arc<dyn SpeechEngines>,
    pool: Synthesizers,
    lease: Option<Lease<Box<dyn Synthesizer>>>,
}

impl Synthesizer for Lazy {
    fn rate(&self) -> u32 {
        self.lease
            .as_ref()
            .and_then(|lease| lease.as_ref())
            .map_or(0, |each| each.rate())
    }

    fn synthesize(
        &mut self,
        text: &str,
        language: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> HarnessResult<Option<Vec<f32>>> {
        if self.lease.is_none() {
            let (engines, slot) = (&self.engines, &self.slot);
            self.lease = Some(self.pool.take(slot.clone(), || {
                engines.synthesizer(&slot.model, slot.voice)
            })?);
        }
        self.lease
            .as_mut()
            .and_then(|lease| lease.as_mut())
            .ok_or_else(|| HarnessError::internal("the voice is gone"))?
            .synthesize(text, language, cancelled)
    }
}

/// The mouth: one voice at a time, played at the pace of a sound device.
pub(super) struct Speaker {
    slot: Slot,
    rate: u32,
    narrator: Narrator,
    stopping: Arc<AtomicBool>,
    turn: Arc<Mutex<()>>,
    device: Option<JoinHandle<()>>,
    pub used: Instant,
}

impl Speaker {
    pub fn start(
        speak: &Speak,
        engines: &Arc<dyn SpeechEngines>,
        pool: &Synthesizers,
        epoch: &AudioEpoch,
        out: &Outbox,
    ) -> HarnessResult<Self> {
        if !RATES.contains(&speak.rate) {
            return Err(HarnessError::invalid("no sound device runs at this rate"));
        }
        let slot = slot_of(speak);
        let voice = Lazy {
            slot: slot.clone(),
            engines: engines.clone(),
            pool: pool.clone(),
            lease: None,
        };
        let (narrator, player) = Narrator::start(Box::new(voice), epoch.clone(), speak.rate)?;
        let stopping = Arc::new(AtomicBool::new(false));
        let turn = Arc::<Mutex<()>>::default();
        let device = Device {
            player,
            epoch: epoch.clone(),
            out: out.clone(),
            stopping: stopping.clone(),
            turn: turn.clone(),
            frame: frame_samples(speak.rate),
        };
        let device = spawn_realtime("lattice-play", move || device.run())
            .map_err(|error| HarnessError::internal(format!("playing thread: {error}")))?;
        Ok(Self {
            slot,
            rate: speak.rate,
            narrator,
            stopping,
            turn,
            device: Some(device),
            used: Instant::now(),
        })
    }

    pub fn fits(&self, speak: &Speak) -> bool {
        self.slot == slot_of(speak) && self.rate == speak.rate
    }

    /// Queues the text and returns the names of its sentences.
    pub fn say(&mut self, speak: &Speak, grants: &Grants) -> HarnessResult<Vec<String>> {
        self.used = Instant::now();
        let gate = Arc::new(Grant {
            name: speak.grant.clone(),
            grants: grants.clone(),
        });
        let mut names = Vec::new();
        for (index, text) in sentences(&speak.text).into_iter().enumerate() {
            let id = format!("{}#{index}", speak.answer);
            self.narrator.say(Voice {
                id: id.clone(),
                language: language_of(&text, &speak.language).into(),
                text,
                gate: gate.clone(),
            })?;
            names.push(id);
        }
        Ok(names)
    }

    /// Reports what ended since the last look, and says whether something is still going on.
    pub fn look(&mut self, out: &Outbox) -> bool {
        let receipts = self.narrator.finished();
        if !receipts.is_empty() {
            self.delivered();
            out.tell(Notice::Spoken { receipts });
        }
        if let Some(reason) = self.narrator.refusal() {
            self.cut(&reason, out);
        }
        let busy = self.narrator.busy();
        if busy {
            self.used = Instant::now();
        }
        busy
    }

    /// Reports what was heard of everything that the last interruption cut off.
    pub fn cut(&mut self, reason: &str, out: &Outbox) -> Option<SpokenReport> {
        let report = self.narrator.report(reason);
        if report.receipts.is_empty() {
            return None;
        }
        self.delivered();
        out.tell(Notice::Revoke(report.clone()));
        Some(report)
    }

    /// Waits until the sound that the receipts count is on its way to the host.
    fn delivered(&self) {
        drop(self.turn.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Ends on a thread of its own, because a sentence in the making has to end first.
    pub fn retire(self) {
        let _ = spawn_worker("lattice-close", move || drop(self));
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(device) = self.device.take() {
            let _ = device.join();
        }
    }
}

fn slot_of(speak: &Speak) -> Slot {
    Slot {
        domain: speak.domain.clone(),
        model: speak.synthesizer.clone(),
        voice: speak.voice,
        language: None,
    }
}

/// Stands in for the sound device and hands its sound to the host.
struct Device {
    player: Player,
    epoch: AudioEpoch,
    out: Outbox,
    stopping: Arc<AtomicBool>,
    /// Held from the moment a frame counts as heard until it is sent.
    turn: Arc<Mutex<()>>,
    frame: usize,
}

impl Device {
    fn run(mut self) {
        let mut sound = vec![0_i16; self.frame];
        let step = Duration::from_millis(u64::from(FRAME_MS));
        let mut due = Instant::now();
        while !self.stopping.load(Ordering::SeqCst) {
            let turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
            let audio_epoch = self.epoch.current();
            self.player.fill(&mut sound);
            if sound.iter().any(|sample| *sample != 0) {
                self.out.hurry(&Event::Notice(Notice::Sound {
                    audio_epoch,
                    pcm: pack(&sound),
                }));
            }
            drop(turn);
            due += step;
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            } else {
                due = now;
            }
        }
    }
}
