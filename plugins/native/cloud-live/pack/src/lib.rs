//! Asks a live speech service in the cloud. Only what the owner approved leaves this computer, only
//! through the egress process, and never anything that has to stay here.

pub mod provider;
pub mod receipt;

use std::time::{Duration, Instant};

use audio_text_edit::resample::to_rate;
use audio_text_edit::source::decode;
use audio_text_edit::wav::{SampleFormat, WavWriter};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_pack_sdk::{
    input, read_all, Blob, Confidentiality, EffectRequest, ErrorCode, Grant, Host, Integrity,
    Outcome, Pack, PackError, PackResult, Request, StreamId, StreamProtocol, StreamRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::provider::{Heard, Provider, REPLY_RATE};
use crate::receipt::{after, Disclosure, Part, Receipt};

const MAX_SECONDS: f64 = 120.0;
const MAX_PICTURES: usize = 8;
const MAX_PICTURE: u64 = 4 * 1024 * 1024;
const MAX_REPLY: usize = 64 * 1024 * 1024;
/// Largest part of a screen that may be sent.
const MAX_SCREEN_SHARE: f64 = 0.5;
const READY: Duration = Duration::from_secs(15);
const LOOK_MS: u32 = 100;

/// The pack.
#[derive(Debug, Default)]
pub struct CloudLive;

/// Where a picture of the screen was cut out.
#[derive(Debug, Clone, Deserialize)]
struct Region {
    name: String,
    width: u32,
    height: u32,
    screen_width: u32,
    screen_height: u32,
    /// Private things in it were covered.
    redacted: bool,
}

#[derive(Debug, Deserialize)]
struct TalkInput {
    provider: Provider,
    model: String,
    credential: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    regions: Vec<Region>,
    #[serde(default = "usual_time")]
    seconds: u64,
}

fn usual_time() -> u64 {
    60
}

#[derive(Deserialize)]
struct ReceiptsInput {
    #[serde(default)]
    after: Option<String>,
    #[serde(default = "usual_receipts")]
    limit: u32,
}

fn usual_receipts() -> u32 {
    50
}

#[derive(Serialize)]
struct Reply {
    kind: &'static str,
    instructions: bool,
    text: String,
    /// What the service understood.
    question: String,
}

fn hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Everything that is to be sent.
struct Load {
    text: String,
    instructions: String,
    pictures: Vec<(String, Vec<u8>)>,
    samples: Vec<u8>,
    parts: Vec<Part>,
}

/// Refuses what has to stay on this computer. It looks at labels only and reads no content.
fn check_labels(request: &Request, regions: &[Region]) -> PackResult<()> {
    let stays = |confidentiality| {
        !matches!(
            confidentiality,
            Confidentiality::Public | Confidentiality::Workspace
        )
    };
    if stays(request.label.confidentiality) {
        return Err(PackError::denied(
            "this conversation has to stay on this computer",
        ));
    }
    for blob in &request.blobs {
        if stays(blob.label.confidentiality) {
            return Err(PackError::denied(format!(
                "`{}` has to stay on this computer",
                blob.name
            )));
        }
        if blob.slot != "pictures" || blob.label.integrity != Integrity::ScreenPixels {
            continue;
        }
        let region = regions
            .iter()
            .find(|region| region.name == blob.name)
            .ok_or_else(|| {
                PackError::denied(format!(
                    "`{}` shows a screen, but not which part of it",
                    blob.name
                ))
            })?;
        let area = f64::from(region.width) * f64::from(region.height);
        let screen = f64::from(region.screen_width) * f64::from(region.screen_height);
        if area > screen * MAX_SCREEN_SHARE {
            return Err(PackError::denied(format!(
                "`{}` shows most of the screen",
                blob.name
            )));
        }
        if !region.redacted {
            return Err(PackError::denied(format!(
                "private things in `{}` are not covered",
                blob.name
            )));
        }
    }
    Ok(())
}

/// Width and height that a PNG or JPEG file names in its header.
fn picture_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let two = |at: usize| {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let four = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((four(16)?, four(20)?));
    }
    let mut at = 2;
    while bytes.starts_with(&[0xff, 0xd8]) && *bytes.get(at)? == 0xff {
        let kind = *bytes.get(at + 1)?;
        if matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc) {
            return Some((two(at + 7)?, two(at + 5)?));
        }
        at += 2 + two(at + 2)? as usize;
    }
    None
}

fn load(host: &dyn Host, request: &Request, input: &TalkInput) -> PackResult<Load> {
    let mut parts = Vec::new();
    let mut part = |kind: &str, name: &str, bytes: &[u8]| {
        if !bytes.is_empty() {
            parts.push(Part {
                kind: kind.into(),
                name: name.into(),
                sha256: hex(bytes),
                bytes: bytes.len() as u64,
            });
        }
    };
    part("instructions", "", input.instructions.as_bytes());
    part("text", "", input.text.as_bytes());
    let blobs: Vec<&Blob> = request
        .blobs
        .iter()
        .filter(|blob| blob.slot == "pictures")
        .collect();
    if blobs.len() > MAX_PICTURES {
        return Err(
            PackError::invalid(format!("at most {MAX_PICTURES} pictures")).at("/inputs/pictures"),
        );
    }
    let mut pictures = Vec::new();
    for blob in blobs {
        let bytes = read_all(host, blob, MAX_PICTURE)?;
        let size = picture_size(&bytes).ok_or_else(|| {
            PackError::invalid(format!("`{}` is neither PNG nor JPEG", blob.name))
        })?;
        let region = input.regions.iter().find(|region| region.name == blob.name);
        if region.is_some_and(|region| size != (region.width, region.height)) {
            return Err(PackError::denied(format!(
                "`{}` has another size than was said",
                blob.name
            )));
        }
        part("picture", &blob.name, &bytes);
        let png = bytes.starts_with(b"\x89PNG");
        pictures.push((
            if png { "image/png" } else { "image/jpeg" }.to_owned(),
            bytes,
        ));
    }
    let mut samples = Vec::new();
    if let Some(blob) = request.blob("speech") {
        let pcm = decode(host, blob)?;
        if pcm.seconds() > MAX_SECONDS {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "speech may last two minutes",
            ));
        }
        let mut pcm = to_rate(host, pcm, input.provider.rate())?;
        let channels = pcm.channels;
        for frame in pcm.to_vec()?.chunks_exact(channels) {
            let mean = frame.iter().sum::<f32>() / channels as f32;
            let sample = (mean * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16;
            samples.extend_from_slice(&sample.to_le_bytes());
        }
        part("speech", &blob.name, &samples);
    }
    if input.text.trim().is_empty() && samples.is_empty() {
        return Err(PackError::invalid("say or write something").at("/text"));
    }
    Ok(Load {
        text: input.text.clone(),
        instructions: input.instructions.clone(),
        pictures,
        samples,
        parts,
    })
}

/// An open session that counts what goes out.
struct Session<'a> {
    host: &'a dyn Host,
    stream: StreamId,
    provider: Provider,
    held: Vec<u8>,
    sent: u64,
    /// End of the approval. Nothing goes out after it.
    until: Instant,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        let _ = self.host.stream_close(self.stream);
    }
}

impl Session<'_> {
    fn check(&self) -> PackResult<()> {
        if self.host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        Ok(())
    }

    fn send(&mut self, message: &Value, content: usize) -> PackResult<()> {
        self.check()?;
        if Instant::now() >= self.until {
            return Err(PackError::denied(
                "the approval ended before everything was sent",
            ));
        }
        // WHY: bytes count before they go out, so that a failure never makes the receipt too small.
        self.sent += content as u64;
        self.host
            .stream_write(self.stream, message.to_string().as_bytes())
    }

    /// Everything that arrived until now. It waits a moment when nothing did.
    fn hear(&mut self) -> PackResult<Vec<Heard>> {
        self.check()?;
        let part = self.host.stream_read(self.stream, 1024 * 1024, LOOK_MS)?;
        self.held.extend_from_slice(&part);
        if self.held.len() > MAX_REPLY {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "a message of the service is too long",
            ));
        }
        let mut heard = Vec::new();
        let mut messages = serde_json::Deserializer::from_slice(&self.held).into_iter::<Value>();
        let mut used = 0;
        for message in messages.by_ref() {
            match message {
                Ok(message) => heard.extend(self.provider.read(&message)),
                Err(error) if error.is_eof() => break,
                Err(_) => {
                    return Err(PackError::new(
                        ErrorCode::Unavailable,
                        "the service answered in an unknown way",
                    ));
                }
            }
        }
        used += messages.byte_offset();
        self.held.drain(..used);
        Ok(heard)
    }

    fn wait_until_ready(&mut self) -> PackResult<()> {
        let until = Instant::now() + READY;
        while Instant::now() < until {
            for heard in self.hear()? {
                match heard {
                    Heard::Ready => return Ok(()),
                    Heard::Failed(reason) => return Err(refused(&reason)),
                    _ => {}
                }
            }
        }
        Err(PackError::new(
            ErrorCode::TimedOut,
            "the service does not answer",
        ))
    }

    fn say(&mut self, load: &Load) -> PackResult<()> {
        let provider = self.provider;
        if let Some(begin) = provider.begin() {
            self.send(&begin, 0)?;
        }
        for (media_type, bytes) in &load.pictures {
            self.send(&provider.picture(media_type, bytes), bytes.len())?;
        }
        if !load.text.is_empty() {
            self.send(&provider.text(&load.text), load.text.len())?;
        }
        let tenth = provider.rate() as usize / 10 * 2;
        for samples in load.samples.chunks(tenth) {
            self.send(&provider.audio(samples), samples.len())?;
        }
        for message in provider.end(!load.samples.is_empty()) {
            self.send(&message, 0)?;
        }
        Ok(())
    }
}

fn refused(reason: &str) -> PackError {
    let reason: String = reason
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect();
    PackError::new(
        ErrorCode::Unavailable,
        format!("the service refused: {reason}"),
    )
}

/// What came back.
#[derive(Default)]
struct Answer {
    audio: Vec<u8>,
    text: String,
    question: String,
    first_audio_ms: Option<u64>,
    finished: bool,
}

fn listen(session: &mut Session<'_>, answer: &mut Answer, time: Duration) -> PackResult<()> {
    let asked = Instant::now();
    while asked.elapsed() < time {
        for heard in session.hear()? {
            match heard {
                Heard::Ready => {}
                Heard::Audio(bytes) => {
                    answer
                        .first_audio_ms
                        .get_or_insert(asked.elapsed().as_millis() as u64);
                    session.host.emit(
                        "audio",
                        &json!({"rate": REPLY_RATE, "pcm16": STANDARD.encode(&bytes)}),
                    )?;
                    if answer.audio.len() + bytes.len() > MAX_REPLY {
                        return Err(PackError::new(
                            ErrorCode::LimitExceeded,
                            "the answer is too long",
                        ));
                    }
                    answer.audio.extend(bytes);
                }
                Heard::Text(text) => {
                    session
                        .host
                        .emit("text", &json!({"kind": "web_content", "text": text}))?;
                    answer.text.push_str(&text);
                }
                Heard::Question(text) => answer.question.push_str(&text),
                Heard::Finished => {
                    answer.finished = true;
                    return Ok(());
                }
                Heard::Failed(reason) => return Err(refused(&reason)),
            }
        }
    }
    Ok(())
}

fn ask(host: &dyn Host, request: &Request, input: &TalkInput, parts: &[Part]) -> PackResult<Grant> {
    let bytes: u64 = parts.iter().map(|part| part.bytes).sum();
    let origin = input.provider.origin();
    let summary = if request.locale.starts_with("ko") {
        format!(
            "{origin}로 {}개 항목, {bytes}바이트를 보냅니다. 보낸 내용은 되돌릴 수 없습니다.",
            parts.len()
        )
    } else {
        format!(
            "Send {} items ({bytes} bytes) to {origin}. What was sent cannot be taken back.",
            parts.len()
        )
    };
    let grant = host.authorize(&EffectRequest {
        kind: "cloud.disclose".into(),
        summary,
        payload: json!({
            "origin": origin,
            "model": input.model,
            "max_bytes": bytes,
            "parts": parts,
            "text": input.text,
            "instructions": input.instructions,
        }),
    })?;
    if grant.id.is_empty() || grant.expires_at_ms <= request.now_ms {
        return Err(PackError::denied("the approval is no longer valid"));
    }
    Ok(grant)
}

fn talk(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: TalkInput = input(request)?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._".contains(c);
    if !input.model.chars().all(plain) {
        return Err(PackError::invalid("this is not the name of a model").at("/model"));
    }
    check_labels(request, &input.regions)?;
    let load = load(host, request, &input)?;
    let began = Instant::now();
    let grant = ask(host, request, &input, &load.parts)?;
    let mut receipt = Receipt {
        id: format!(
            "{:014}-{}",
            request.now_ms,
            &hex(&request.seed.to_be_bytes())[..8]
        ),
        at_ms: request.now_ms,
        provider: input.provider,
        origin: input.provider.origin().into(),
        model: input.model.clone(),
        grant: grant.id,
        parts: load.parts.clone(),
        disclosure: Disclosure::DisclosedIrrevocable,
        sent_bytes: None,
    };
    receipt.save(host)?;
    let mut answer = Answer::default();
    let mut sent = 0;
    let result = host
        .stream_open(&StreamRequest {
            protocol: StreamProtocol::WebSocket,
            address: input.provider.address(&input.model),
            headers: Vec::new(),
            credential: Some(input.credential.clone()),
        })
        .and_then(|stream| {
            let mut session = Session {
                host,
                stream,
                provider: input.provider,
                held: Vec::new(),
                sent: 0,
                until: began + Duration::from_millis(grant.expires_at_ms - request.now_ms),
            };
            let greeting = input.provider.greeting(&input.model, &load.instructions);
            let result = session
                .send(&greeting, load.instructions.len())
                .and_then(|()| session.wait_until_ready())
                .and_then(|()| session.say(&load))
                .and_then(|()| {
                    listen(
                        &mut session,
                        &mut answer,
                        Duration::from_secs(input.seconds),
                    )
                });
            sent = session.sent;
            result
        });
    receipt.sent_bytes = Some(sent);
    if sent == 0 {
        receipt.disclosure = Disclosure::Withheld;
    }
    receipt.save(host)?;
    result?;
    let mut outcome = Outcome::of(&json!({
        "reply": Reply {
            kind: "web_content",
            instructions: false,
            text: answer.text,
            question: answer.question,
        },
        "finished": answer.finished,
        "first_audio_ms": answer.first_audio_ms,
        "receipt": receipt,
    }))?;
    if !answer.audio.is_empty() {
        let mut wav = WavWriter::create(1, REPLY_RATE, SampleFormat::Pcm16)?;
        let samples = answer.audio.as_chunks::<2>().0.iter();
        let samples: Vec<f32> = samples
            .map(|bytes| f32::from(i16::from_le_bytes(*bytes)) / 32_768.0)
            .collect();
        wav.write(&samples)?;
        outcome.files.push(wav.finish("reply.wav")?);
    }
    Ok(outcome)
}

impl Pack for CloudLive {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "talk" => talk(host, request),
            "receipts" => {
                let input: ReceiptsInput = input(request)?;
                let receipts = after(host, input.after.as_deref(), input.limit)?;
                Ok(Outcome::json(json!({"receipts": receipts})))
            }
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
