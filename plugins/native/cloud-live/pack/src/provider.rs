//! What the two services expect to hear and what they answer.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Rate of the speech that both services answer with.
pub const REPLY_RATE: u32 = 24_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Gemini,
    Openai,
}

/// Something that a service sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    Ready,
    /// 16-bit samples at [`REPLY_RATE`].
    Audio(Vec<u8>),
    /// Words of the answer.
    Text(String),
    /// Words that the service understood.
    Question(String),
    Finished,
    Failed(String),
}

impl Provider {
    pub fn origin(self) -> &'static str {
        match self {
            Self::Gemini => "wss://generativelanguage.googleapis.com",
            Self::Openai => "wss://api.openai.com",
        }
    }

    pub fn address(self, model: &str) -> String {
        match self {
            Self::Gemini => format!(
                "{}/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent",
                self.origin()
            ),
            Self::Openai => format!("{}/v1/realtime?model={model}", self.origin()),
        }
    }

    /// Rate of the speech that the service takes.
    pub fn rate(self) -> u32 {
        match self {
            Self::Gemini => 16_000,
            Self::Openai => 24_000,
        }
    }

    /// The first message. It has no content of the owner except the instructions.
    pub fn greeting(self, model: &str, instructions: &str) -> Value {
        match self {
            Self::Gemini => json!({"setup": {
                "model": format!("models/{model}"),
                "generationConfig": {"responseModalities": ["AUDIO"]},
                "systemInstruction": {"parts": [{"text": instructions}]},
                "realtimeInputConfig": {"automaticActivityDetection": {"disabled": true}},
                "inputAudioTranscription": {},
                "outputAudioTranscription": {},
            }}),
            Self::Openai => json!({"type": "session.update", "session": {
                "type": "realtime",
                "model": model,
                "instructions": instructions,
                "output_modalities": ["audio"],
                "audio": {
                    "input": {"format": {"type": "audio/pcm", "rate": 24_000}, "turn_detection": null},
                    "output": {"format": {"type": "audio/pcm", "rate": REPLY_RATE}},
                },
            }}),
        }
    }

    pub fn begin(self) -> Option<Value> {
        (self == Self::Gemini).then(|| json!({"realtimeInput": {"activityStart": {}}}))
    }

    pub fn picture(self, media_type: &str, bytes: &[u8]) -> Value {
        let data = STANDARD.encode(bytes);
        match self {
            Self::Gemini => {
                json!({"realtimeInput": {"video": {"mimeType": media_type, "data": data}}})
            }
            Self::Openai => json!({"type": "conversation.item.create", "item": {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_image", "image_url": format!("data:{media_type};base64,{data}")}],
            }}),
        }
    }

    pub fn text(self, text: &str) -> Value {
        match self {
            Self::Gemini => json!({"realtimeInput": {"text": text}}),
            Self::Openai => json!({"type": "conversation.item.create", "item": {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": text}],
            }}),
        }
    }

    pub fn audio(self, samples: &[u8]) -> Value {
        let data = STANDARD.encode(samples);
        match self {
            Self::Gemini => {
                json!({"realtimeInput": {"audio": {"mimeType": "audio/pcm;rate=16000", "data": data}}})
            }
            Self::Openai => json!({"type": "input_audio_buffer.append", "audio": data}),
        }
    }

    /// Ends the question and asks for the answer.
    pub fn end(self, spoken: bool) -> Vec<Value> {
        match self {
            Self::Gemini => vec![json!({"realtimeInput": {"activityEnd": {}}})],
            Self::Openai => {
                let mut messages = Vec::new();
                if spoken {
                    messages.push(json!({"type": "input_audio_buffer.commit"}));
                }
                messages.push(json!({"type": "response.create"}));
                messages
            }
        }
    }

    pub fn read(self, message: &Value) -> Vec<Heard> {
        match self {
            Self::Gemini => gemini(message),
            Self::Openai => openai(message),
        }
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn samples(value: &Value) -> Heard {
    let bytes = value.as_str().and_then(|data| STANDARD.decode(data).ok());
    bytes.map_or_else(
        || Heard::Failed("sound that cannot be read".into()),
        Heard::Audio,
    )
}

fn gemini(message: &Value) -> Vec<Heard> {
    if message.get("setupComplete").is_some() {
        return vec![Heard::Ready];
    }
    if message.get("goAway").is_some() {
        return vec![Heard::Failed("the service ends the session".into())];
    }
    if let Some(error) = message.get("error") {
        return vec![Heard::Failed(text(&error["message"]).unwrap_or_default())];
    }
    let content = &message["serverContent"];
    let mut heard = Vec::new();
    heard.extend(text(&content["inputTranscription"]["text"]).map(Heard::Question));
    for part in content["modelTurn"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if part["inlineData"]["data"].is_string() {
            heard.push(samples(&part["inlineData"]["data"]));
        }
    }
    heard.extend(text(&content["outputTranscription"]["text"]).map(Heard::Text));
    if content["turnComplete"] == true {
        heard.push(Heard::Finished);
    }
    heard
}

fn openai(message: &Value) -> Vec<Heard> {
    match message["type"].as_str() {
        Some("session.updated") => vec![Heard::Ready],
        Some("response.output_audio.delta") => vec![samples(&message["delta"])],
        Some("response.output_audio_transcript.delta") => text(&message["delta"])
            .map(Heard::Text)
            .into_iter()
            .collect(),
        Some("conversation.item.input_audio_transcription.completed") => {
            text(&message["transcript"])
                .map(Heard::Question)
                .into_iter()
                .collect()
        }
        Some("response.done") => {
            let status = message["response"]["status"].as_str();
            if status.is_none_or(|status| status == "completed") {
                vec![Heard::Finished]
            } else {
                let reason = text(&message["response"]["status_details"]["error"]["message"]);
                vec![Heard::Failed(
                    reason.unwrap_or_else(|| "the answer was not finished".into()),
                )]
            }
        }
        Some("error") => vec![Heard::Failed(
            text(&message["error"]["message"]).unwrap_or_default(),
        )],
        _ => Vec::new(),
    }
}
