use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;

use lattice_harness_api::{HarnessError, HarnessResult};

use super::engines::SpeechEngines;
use super::outbox::Outbox;
use super::pool::{Lease, Pool, Slot};
use super::server::Message;
use super::wire::{Event, Listen, Notice};
use crate::asr::{Recognizer, StreamConfig, StreamingRecognizer, TranscriptEvent};
use crate::audio::SPEECH_RATE;
use crate::barge::{BargeConfig, BargeEvent, BargeIn, Capture, Heard, Interrupter, Listener};
use crate::command;
use crate::runtime::spawn_worker;

/// The sound from before the start of speech was noticed.
const LEAD_MS: u64 = 400;

pub(super) type Recognizers = Pool<Box<dyn Recognizer>>;

impl Recognizer for Lease<Box<dyn Recognizer>> {
    fn longest(&self) -> usize {
        self.as_ref().map_or(1, |each| each.longest())
    }

    fn transcribe(&mut self, speech: &[f32]) -> HarnessResult<String> {
        self.as_mut()
            .ok_or_else(|| HarnessError::internal("the recognizer is gone"))?
            .transcribe(speech)
    }

    fn expect_commands(&mut self, expected: bool) {
        if let Some(recognizer) = self.as_mut() {
            recognizer.expect_commands(expected);
        }
    }
}

enum Sound {
    Begin(u64),
    Speech(Vec<i16>),
    End,
}

/// The ear: the listening thread and the thread that writes down what it hears.
pub(super) struct Hearing {
    pub capture: Capture,
    listener: Option<Listener>,
    writer: Option<JoinHandle<()>>,
}

fn milliseconds(at: u64) -> u64 {
    at * 1_000 / u64::from(SPEECH_RATE)
}

impl Hearing {
    pub fn start(
        listen: Listen,
        engines: &Arc<dyn SpeechEngines>,
        recognizers: &Recognizers,
        interrupter: &Interrupter,
        out: &Outbox,
        inbox: &mpsc::Sender<Message>,
    ) -> HarnessResult<Self> {
        let config = BargeConfig::default();
        let detectors =
            std::cell::RefCell::new(engines.detectors(&listen.activity, config.lanes.max(1))?);
        let barge = BargeIn::new(config, listen.echo, interrupter.clone(), || {
            detectors
                .borrow_mut()
                .pop()
                .ok_or_else(|| HarnessError::internal("too few detectors"))
        })?;
        let (sounds, writer) = match listen.recognizer {
            None => (None, None),
            Some(model) => {
                let slot = Slot {
                    domain: listen.domain,
                    model,
                    voice: 0,
                    language: listen.language,
                };
                let (sender, sounds) = mpsc::channel();
                let writer = Writer {
                    slot,
                    engines: engines.clone(),
                    recognizers: recognizers.clone(),
                    out: out.clone(),
                };
                let thread = spawn_worker("lattice-write-down", move || writer.run(&sounds))
                    .map_err(|error| HarnessError::internal(format!("text thread: {error}")))?;
                (Some(sender), Some(thread))
            }
        };
        let (out, inbox) = (out.clone(), inbox.clone());
        let (listener, capture) = Listener::start(barge, move |heard| {
            let sound = match heard {
                Heard::Event(event) => {
                    out.hurry(&Event::Barge(event));
                    match event {
                        BargeEvent::SpeechSuspected { .. } | BargeEvent::SpeechDismissed { .. } => {
                            return;
                        }
                        BargeEvent::SpeechStarted { at, .. } => {
                            let _ = inbox.send(Message::Interrupted("barge_in"));
                            Sound::Begin(milliseconds(at).saturating_sub(LEAD_MS))
                        }
                        BargeEvent::SpeechEnded { .. } => Sound::End,
                    }
                }
                Heard::Speech(samples) => Sound::Speech(samples.to_vec()),
                Heard::Failed(reason) => {
                    out.hurry(&Event::Notice(Notice::Failed {
                        what: "listen".into(),
                        reason,
                    }));
                    let _ = inbox.send(Message::Interrupted("listening_failed"));
                    Sound::End
                }
            };
            if let Some(sounds) = &sounds {
                let _ = sounds.send(sound);
            }
        })?;
        Ok(Self {
            capture,
            listener: Some(listener),
            writer,
        })
    }

    pub fn talk_key(&self, down: bool) {
        if let Some(listener) = &self.listener {
            listener.talk_key(down);
        }
    }

    /// Stops listening and waits for the last text.
    pub fn stop(mut self) {
        self.listener.take();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

struct Writer {
    slot: Slot,
    engines: Arc<dyn SpeechEngines>,
    recognizers: Recognizers,
    out: Outbox,
}

impl Writer {
    fn run(self, sounds: &mpsc::Receiver<Sound>) {
        while let Ok(sound) = sounds.recv() {
            let Sound::Begin(start_ms) = sound else {
                continue;
            };
            if let Err(error) = self.write_down(start_ms, sounds) {
                self.out.tell(Notice::Failed {
                    what: "recognize".into(),
                    reason: error.to_string(),
                });
            }
        }
    }

    /// Writes down one stretch of speech, and lets the model go afterwards.
    fn write_down(&self, start_ms: u64, sounds: &mpsc::Receiver<Sound>) -> HarnessResult<()> {
        let mut lease = self.recognizers.take(self.slot.clone(), || {
            self.engines
                .recognizer(&self.slot.model, self.slot.language.as_deref())
        })?;
        lease.expect_commands(true);
        let mut stream = StreamingRecognizer::new(Box::new(lease), StreamConfig::default());
        stream.begin(start_ms);
        let mut open = true;
        while open {
            let mut next = sounds.recv().ok();
            open = next.is_some();
            while let Some(sound) = next {
                match sound {
                    Sound::Speech(samples) => stream.push(&samples),
                    Sound::End => {
                        open = false;
                        break;
                    }
                    Sound::Begin(_) => {}
                }
                next = sounds.try_recv().ok();
            }
            if open {
                self.tell(stream.advance()?);
            }
        }
        self.tell(stream.finish()?);
        Ok(())
    }

    fn tell(&self, events: Vec<TranscriptEvent>) {
        for event in events {
            self.out.tell(match event {
                TranscriptEvent::Partial {
                    start_ms,
                    stable,
                    tentative,
                } => Notice::Partial {
                    start_ms,
                    stable,
                    tentative,
                },
                TranscriptEvent::Segment {
                    start_ms,
                    end_ms,
                    text,
                } => Notice::Segment {
                    start_ms,
                    end_ms,
                    command: command::parse(&text),
                    text,
                },
            });
        }
    }
}
