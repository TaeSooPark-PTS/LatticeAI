use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;

use lattice_harness_api::{HarnessError, HarnessResult};

use super::engines::SpeechEngines;
use super::hearing::Recognizers;
use super::outbox::Outbox;
use super::pool::Slot;
use super::wire::{Attend, Minutes, Notice};
use crate::asr::Recognizer;
use crate::meeting::{notes, Meeting, Recorder, Source};
use crate::runtime::spawn_worker;

/// Takes the model for one span at a time, so that a silent meeting does not keep it loaded.
struct Borrowed {
    slot: Slot,
    engines: Arc<dyn SpeechEngines>,
    recognizers: Recognizers,
    longest: usize,
}

impl Borrowed {
    fn new(
        slot: Slot,
        engines: Arc<dyn SpeechEngines>,
        recognizers: Recognizers,
    ) -> HarnessResult<Self> {
        let longest = recognizers
            .take(slot.clone(), || {
                engines.recognizer(&slot.model, slot.language.as_deref())
            })?
            .longest();
        Ok(Self {
            slot,
            engines,
            recognizers,
            longest,
        })
    }
}

impl Recognizer for Borrowed {
    fn longest(&self) -> usize {
        self.longest
    }

    fn transcribe(&mut self, speech: &[f32]) -> HarnessResult<String> {
        let mut lease = self.recognizers.take(self.slot.clone(), || {
            self.engines
                .recognizer(&self.slot.model, self.slot.language.as_deref())
        })?;
        lease.expect_commands(false);
        lease.transcribe(speech)
    }
}

enum Turn {
    Sound {
        source: Source,
        at_ms: Option<u64>,
        samples: Vec<i16>,
    },
    End,
}

/// Takes the notes of one meeting. Dropping it before its end throws them away.
pub(super) struct Scribe {
    turns: mpsc::Sender<Turn>,
    thread: JoinHandle<()>,
}

impl Scribe {
    pub fn start(
        attend: Attend,
        engines: &Arc<dyn SpeechEngines>,
        recognizers: &Recognizers,
        out: &Outbox,
    ) -> HarnessResult<Self> {
        let mut detectors = engines.detectors(&attend.activity, 2)?;
        let (Some(system), Some(microphone)) = (detectors.pop(), detectors.pop()) else {
            return Err(HarnessError::internal("too few detectors"));
        };
        let slot = Slot {
            domain: attend.domain,
            model: attend.recognizer.clone(),
            voice: 0,
            language: attend.language.clone(),
        };
        let recognizer = Borrowed::new(slot, engines.clone(), recognizers.clone())?;
        let known = attend
            .known
            .into_iter()
            .map(|segment| (segment.key, segment.text))
            .collect();
        let recorder = Recorder::new(
            &attend.recognizer,
            Box::new(recognizer),
            [microphone, system],
            known,
        );
        let (turns, inbox) = mpsc::channel();
        let (meeting, out) = (attend.meeting, out.clone());
        let thread = spawn_worker("lattice-minutes", move || {
            write_down(meeting, recorder, &inbox, &out);
        })
        .map_err(|error| HarnessError::internal(format!("meeting thread: {error}")))?;
        Ok(Self { turns, thread })
    }

    pub fn hear(&self, source: Source, at_ms: Option<u64>, samples: Vec<i16>) {
        let _ = self.turns.send(Turn::Sound {
            source,
            at_ms,
            samples,
        });
    }

    /// Asks for the notes. They follow as an event.
    pub fn end(&self) {
        let _ = self.turns.send(Turn::End);
    }

    pub fn writes(&self) -> bool {
        !self.thread.is_finished()
    }
}

fn write_down(
    meeting: Meeting,
    mut recorder: Recorder,
    turns: &mpsc::Receiver<Turn>,
    out: &Outbox,
) {
    while let Ok(turn) = turns.recv() {
        let ended = matches!(turn, Turn::End);
        let result = match turn {
            Turn::Sound {
                source,
                at_ms,
                samples,
            } => recorder.hear(source, at_ms, &samples),
            Turn::End => recorder.finish(),
        };
        for segment in recorder.fresh() {
            out.tell(Notice::MeetingSegment {
                meeting: meeting.id.clone(),
                segment: segment.clone(),
            });
        }
        if let Err(error) = result {
            out.tell(Notice::Failed {
                what: "meeting".into(),
                reason: error.to_string(),
            });
        }
        if ended {
            out.tell(Notice::MeetingEnded {
                written: recorder.written(),
                minutes: Box::new(Minutes::new(notes(meeting, &recorder.segments()))),
            });
            return;
        }
    }
}
