use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_store_api::mutation::MutationBatch;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::barge::{BargeEvent, EchoControl};
use crate::command::VoiceCommand;
use crate::meeting::{Meeting, MeetingNotes, Segment, Source, Written};
use crate::models::SpeechModelKind;
use crate::tts::{SpeechReceipt, SpokenReport};

/// Counts up when a frame changes its meaning.
pub const PROTOCOL: u32 = 1;

/// What the host sends. Without an `id` nothing is answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// The answer to one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Answer {
    Result { id: u64, result: Value },
    Error { id: u64, error: String },
}

/// Starts to listen. `domain` keeps the models of different owners apart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listen {
    pub domain: String,
    pub activity: String,
    /// Without one, only speech itself is noticed, and no text is made.
    #[serde(default)]
    pub recognizer: Option<String>,
    /// The language that is spoken, for a recogniser of many languages.
    #[serde(default)]
    pub language: Option<String>,
    pub echo: EchoControl,
}

/// Reads an approved text aloud. The text is spoken for as long as `grant` stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Speak {
    pub domain: String,
    pub synthesizer: String,
    #[serde(default)]
    pub voice: usize,
    /// Returned in every receipt, with the number of the sentence after a `#`.
    pub answer: String,
    /// What allows the text to be heard. Revoking it silences the text.
    pub grant: String,
    pub text: String,
    /// The language to read in when the letters do not tell it.
    pub language: String,
    /// Samples per second that the output device takes.
    pub rate: u32,
}

/// Starts to take notes of a meeting. Only one meeting is heard at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attend {
    pub domain: String,
    pub activity: String,
    pub recognizer: String,
    /// The language that is spoken, for a recogniser of many languages.
    #[serde(default)]
    pub language: Option<String>,
    pub meeting: Meeting,
    /// Segments of an earlier hearing. What is in them is not recognized again.
    #[serde(default)]
    pub known: Vec<Segment>,
}

/// Sound of a meeting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeetingSound {
    pub source: Source,
    /// Since the beginning of the meeting. Without it the sound follows the last.
    #[serde(default)]
    pub at_ms: Option<u64>,
    pub pcm: String,
}

/// Asks for the notes of a meeting whose segments the host has already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Minute {
    pub meeting: Meeting,
    pub segments: Vec<Segment>,
}

/// The notes, and what the host may write into the graph once the user agrees.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Minutes {
    pub notes: MeetingNotes,
    pub graph: MutationBatch,
}

impl Minutes {
    pub fn new(notes: MeetingNotes) -> Self {
        Self {
            graph: notes.graph(),
            notes,
        }
    }
}

/// One model as the host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeardModel {
    pub name: String,
    pub title: String,
    pub kind: SpeechModelKind,
    pub license: String,
    pub source: String,
    pub languages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    pub installed: bool,
}

/// What the process says on its own.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Event {
    Barge(BargeEvent),
    Notice(Notice),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Notice {
    /// Text that may still change after its stable part. Reading ahead may use the stable part.
    Partial {
        start_ms: u64,
        stable: String,
        tentative: String,
    },
    /// The final text of a segment, and what it means for the running task.
    Segment {
        start_ms: u64,
        end_ms: u64,
        text: String,
        command: VoiceCommand,
    },
    /// 10 ms of sound for the output device. Sound of an older generation must be thrown away.
    Sound { audio_epoch: u64, pcm: String },
    /// Sentences that were heard to their end.
    Spoken { receipts: Vec<SpeechReceipt> },
    /// The voice was cut off. What had been heard cannot be taken back.
    Revoke(SpokenReport),
    /// Something was said in the meeting.
    MeetingSegment { meeting: String, segment: Segment },
    /// The meeting ended and this is what was said. Parts are missing when `written.failed`
    /// is not 0.
    MeetingEnded {
        written: Written,
        #[serde(flatten)]
        minutes: Box<Minutes>,
    },
    /// Listening or speaking ended because of a fault.
    Failed { what: String, reason: String },
}

/// Writes samples as the pipe carries them.
pub fn pack(samples: &[i16]) -> String {
    let bytes: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    STANDARD.encode(bytes)
}

/// Reads samples as the pipe carries them.
pub fn unpack(text: &str) -> HarnessResult<Vec<i16>> {
    let bytes = STANDARD
        .decode(text)
        .map_err(|error| HarnessError::invalid(format!("sound is not base64: {error}")))?;
    if bytes.len() % 2 != 0 {
        return Err(HarnessError::invalid("sound ends in half a sample"));
    }
    Ok(bytes
        .as_chunks()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect())
}
