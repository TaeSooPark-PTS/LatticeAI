use std::io::{Read, Write};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_ipc_proto::decode_frame;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use super::engines::SpeechEngines;
use super::hearing::{Hearing, Recognizers};
use super::outbox::Outbox;
use super::pool::{Pool, Slot};
use super::scribe::Scribe;
use super::speaker::{Grants, Speaker, Synthesizers};
use super::wire::{unpack, Attend, Frame, Listen, MeetingSound, Minute, Minutes, Speak, PROTOCOL};
use crate::barge::Interrupter;
use crate::meeting::notes;
use crate::runtime::spawn_worker;
use crate::tasks::{task, Loaded, Run};

/// How often running speech is looked at.
const TICK: Duration = Duration::from_millis(20);
const READ_BYTES: usize = 64 * 1024;

/// When unused things are given back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// An unused model is unloaded after this.
    pub model: Duration,
    /// The process ends after this without work.
    pub process: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            model: Duration::from_secs(60),
            process: Duration::from_secs(120),
        }
    }
}

pub(super) enum Message {
    Request(Frame),
    /// The voice was cut off, for this reason.
    Interrupted(&'static str),
    /// The host closed the pipe, or broke the protocol.
    Closed(Option<HarnessError>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revoke {
    /// Without one, everything is silenced but no grant ends.
    #[serde(default)]
    grant: Option<String>,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sound {
    pcm: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    down: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MeetingEnd {
    /// Throws away what was heard.
    #[serde(default)]
    discard: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    abort_epoch: u64,
}

fn params<T: DeserializeOwned>(value: Value) -> HarnessResult<T> {
    serde_json::from_value(value)
        .map_err(|error| HarnessError::invalid(format!("wrong parameters: {error}")))
}

/// Every method that the host may call.
const METHODS: &[&str] = &[
    "hello",
    "models",
    "listen",
    "sound",
    "talk_key",
    "deafen",
    "release",
    "speak",
    "revoke",
    "meeting_start",
    "meeting_sound",
    "meeting_end",
    "meeting_notes",
    "run",
];

/// Reads frames until the pipe closes. A revocation takes effect right here, before anything
/// that waits in front of it.
fn read(
    mut input: impl Read,
    interrupter: &Interrupter,
    grants: &Grants,
    inbox: &mpsc::Sender<Message>,
) -> HarnessResult<()> {
    let mut waiting = Vec::new();
    let mut chunk = vec![0_u8; READ_BYTES];
    loop {
        while let Some((frame, used)) = decode_frame::<Frame>(&waiting)? {
            waiting.drain(..used);
            if frame.method == "revoke" {
                if let Ok(revoke) = params::<Revoke>(frame.params.clone()) {
                    if let Some(grant) = &revoke.grant {
                        grants.revoke(grant);
                    }
                    interrupter.audio.advance();
                }
            }
            if inbox.send(Message::Request(frame)).is_err() {
                return Ok(());
            }
        }
        match input.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(count) => waiting.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(HarnessError::ipc(format!("reading failed: {error}"))),
        }
    }
}

struct Server {
    engines: Arc<dyn SpeechEngines>,
    recognizers: Recognizers,
    synthesizers: Synthesizers,
    tasks: Pool<Loaded>,
    interrupter: Interrupter,
    grants: Grants,
    hearing: Option<Hearing>,
    speaker: Option<Speaker>,
    scribe: Option<Scribe>,
    /// Meetings that ended and whose last words are being written down.
    closing: Vec<Scribe>,
    out: Outbox,
    inbox: mpsc::Sender<Message>,
}

impl Server {
    fn handle(&mut self, method: &str, value: Value) -> HarnessResult<Value> {
        match method {
            "hello" => Ok(json!({
                "protocol": PROTOCOL,
                "version": env!("CARGO_PKG_VERSION"),
            })),
            "models" => serde_json::to_value(self.engines.models())
                .map_err(|error| HarnessError::internal(error.to_string())),
            "listen" => self.listen(params(value)?),
            "sound" => {
                let sound: Sound = params(value)?;
                let samples = unpack(&sound.pcm)?;
                self.ear()?.capture.accept(&samples);
                Ok(Value::Null)
            }
            "talk_key" => {
                let key: Key = params(value)?;
                self.ear()?.talk_key(key.down);
                Ok(Value::Null)
            }
            "deafen" => {
                if let Some(hearing) = self.hearing.take() {
                    hearing.stop();
                }
                Ok(Value::Null)
            }
            "release" => {
                let release: Release = params(value)?;
                let released = self.interrupter.actions.release(release.abort_epoch);
                Ok(json!({ "released": released }))
            }
            "speak" => self.speak(&params(value)?),
            "revoke" => {
                let revoke: Revoke = params(value)?;
                self.interrupter.audio.advance();
                let out = &self.out;
                let report = self
                    .speaker
                    .as_mut()
                    .and_then(|speaker| speaker.cut(&revoke.reason, out));
                Ok(json!({
                    "audio_epoch": self.interrupter.audio.current(),
                    "receipts": report.map(|report| report.receipts).unwrap_or_default(),
                }))
            }
            "meeting_start" => self.attend(params(value)?),
            "meeting_sound" => {
                let sound: MeetingSound = params(value)?;
                let samples = unpack(&sound.pcm)?;
                self.scribe
                    .as_ref()
                    .ok_or_else(|| HarnessError::invalid("there is no meeting"))?
                    .hear(sound.source, sound.at_ms, samples);
                Ok(Value::Null)
            }
            "meeting_end" => {
                let end: MeetingEnd = params(value)?;
                let scribe = self
                    .scribe
                    .take()
                    .ok_or_else(|| HarnessError::invalid("there is no meeting"))?;
                if !end.discard {
                    scribe.end();
                    self.closing.push(scribe);
                }
                Ok(Value::Null)
            }
            "meeting_notes" => {
                let minute: Minute = params(value)?;
                let minutes = Minutes::new(notes(minute.meeting, &minute.segments));
                serde_json::to_value(minutes)
                    .map_err(|error| HarnessError::internal(error.to_string()))
            }
            "run" => self.run(&params(value)?),
            _ => Err(HarnessError::unsupported(format!(
                "there is no method {method}, only {}",
                METHODS.join(", ")
            ))),
        }
    }

    /// Does one task for a pack.
    fn run(&self, run: &Run) -> HarnessResult<Value> {
        let task = task(&run.task)
            .ok_or_else(|| HarnessError::unsupported(format!("the task {}", run.task)))?;
        let slot = Slot {
            domain: run.domain.clone(),
            model: task.name.into(),
            voice: 0,
            language: None,
        };
        let mut loaded = self.tasks.take(slot, || self.engines.task(task))?;
        let outputs = loaded
            .as_mut()
            .ok_or_else(|| HarnessError::internal("the model is gone"))?
            .run(&run.inputs)?;
        serde_json::to_value(outputs).map_err(|error| HarnessError::internal(error.to_string()))
    }

    fn ear(&mut self) -> HarnessResult<&mut Hearing> {
        self.hearing
            .as_mut()
            .ok_or_else(|| HarnessError::invalid("nothing listens"))
    }

    fn listen(&mut self, listen: Listen) -> HarnessResult<Value> {
        if let Some(hearing) = self.hearing.take() {
            hearing.stop();
        }
        self.hearing = Some(Hearing::start(
            listen,
            &self.engines,
            &self.recognizers,
            &self.interrupter,
            &self.out,
            &self.inbox,
        )?);
        Ok(Value::Null)
    }

    fn attend(&mut self, attend: Attend) -> HarnessResult<Value> {
        if self.scribe.is_some() {
            return Err(HarnessError::invalid("another meeting is still heard"));
        }
        self.scribe = Some(Scribe::start(
            attend,
            &self.engines,
            &self.recognizers,
            &self.out,
        )?);
        Ok(Value::Null)
    }

    fn speak(&mut self, speak: &Speak) -> HarnessResult<Value> {
        if let Some(old) = self.speaker.take_if(|speaker| !speaker.fits(speak)) {
            self.interrupter.audio.advance();
            self.retire(old, "voice_changed");
        }
        if self.speaker.is_none() {
            self.speaker = Some(Speaker::start(
                speak,
                &self.engines,
                &self.synthesizers,
                &self.interrupter.audio,
                &self.out,
            )?);
        }
        let Some(speaker) = &mut self.speaker else {
            return Err(HarnessError::internal("the voice is gone"));
        };
        match speaker.say(speak, &self.grants) {
            Ok(sentences) => Ok(json!({
                "audio_epoch": self.interrupter.audio.current(),
                "sentences": sentences,
            })),
            Err(error) => {
                self.interrupter.audio.advance();
                speaker.cut("refused", &self.out);
                Err(error)
            }
        }
    }

    fn retire(&self, mut speaker: Speaker, reason: &str) {
        speaker.cut(reason, &self.out);
        speaker.retire();
    }

    /// Looks after what runs. Returns true while something does.
    fn look(&mut self, limits: Limits) -> bool {
        let out = &self.out;
        let speaking = self
            .speaker
            .as_mut()
            .is_some_and(|speaker| speaker.look(out));
        if let Some(idle) = self
            .speaker
            .take_if(|speaker| speaker.used.elapsed() >= limits.model)
        {
            idle.retire();
        }
        self.recognizers.sweep(limits.model);
        self.synthesizers.sweep(limits.model);
        self.tasks.sweep(limits.model);
        self.closing.retain(Scribe::writes);
        speaking || self.scribe.is_some() || !self.closing.is_empty()
    }
}

/// Serves one host until it closes the pipe or leaves the process without work.
pub fn serve(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    engines: Arc<dyn SpeechEngines>,
    limits: Limits,
) -> HarnessResult<()> {
    let (out, writer) = Outbox::start(output)?;
    let (inbox, messages) = mpsc::channel();
    let mut server = Server {
        engines,
        recognizers: Recognizers::default(),
        synthesizers: Synthesizers::default(),
        tasks: Pool::default(),
        interrupter: Interrupter::default(),
        grants: Grants::default(),
        hearing: None,
        speaker: None,
        scribe: None,
        closing: Vec::new(),
        out,
        inbox: inbox.clone(),
    };
    let (interrupter, grants) = (server.interrupter.clone(), server.grants.clone());
    spawn_worker("lattice-read", move || {
        let ended = read(input, &interrupter, &grants, &inbox);
        let _ = inbox.send(Message::Closed(ended.err()));
    })
    .map_err(|error| HarnessError::internal(format!("reading thread: {error}")))?;
    let mut used = Instant::now();
    let ended = loop {
        match messages.recv_timeout(TICK) {
            Ok(Message::Request(frame)) => {
                used = Instant::now();
                let result = server.handle(&frame.method, frame.params);
                server.out.answer(frame.id, result);
            }
            Ok(Message::Interrupted(reason)) => {
                let out = &server.out;
                if let Some(speaker) = &mut server.speaker {
                    speaker.cut(reason, out);
                }
            }
            Ok(Message::Closed(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => break Ok(()),
            Ok(Message::Closed(Some(error))) => break Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if server.look(limits) {
            used = Instant::now();
        }
        if used.elapsed() >= limits.process {
            break Ok(());
        }
    };
    if let Some(hearing) = server.hearing.take() {
        hearing.stop();
    }
    drop(server);
    let _ = writer.join();
    ended
}
