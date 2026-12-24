//! Talks with services that exist only in memory.

use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use cloud_live_pack::receipt::after;
use cloud_live_pack::CloudLive;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{
    Blob, BlobId, Completion, CompletionRequest, Confidentiality, EffectRequest, ErrorCode, Grant,
    GraphNode, Host, HttpRequest, HttpResponse, Integrity, LogLevel, Outcome, Pack, PackError,
    PackResult, Request, StoreEntry, StoreOp, StreamId, StreamProtocol, StreamRequest, Subgraph,
};
use serde_json::{json, Value};

#[derive(Default)]
struct Wire {
    opened: Vec<StreamRequest>,
    written: Vec<Value>,
    waiting: Vec<u8>,
    closed: usize,
}

/// The usual test host with a service at the other end of its streams.
struct Live {
    memory: MemoryHost,
    wire: Mutex<Wire>,
    /// Refuses the session after the greeting.
    refuses: bool,
    unreachable: bool,
    /// The approval lasts this long.
    grant_ms: Option<u64>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Live {
    fn new(memory: MemoryHost) -> Self {
        Self {
            memory,
            wire: Mutex::default(),
            refuses: false,
            unreachable: false,
            grant_ms: None,
        }
    }

    fn request(&self, input: Value) -> Request {
        self.memory.request("talk", input)
    }

    fn run(&self, request: &Request) -> PackResult<Outcome> {
        self.memory.check_request(request)?;
        let outcome = CloudLive.invoke(self, request)?;
        self.memory.check_result(request, &outcome)?;
        Ok(outcome)
    }

    fn receipts(&self) -> PackResult<Vec<Value>> {
        let receipts = after(&self.memory, None, 50)?;
        Ok(receipts.iter().map(|receipt| json!(receipt)).collect())
    }

    fn answer(&self, message: &Value) -> Vec<Value> {
        let sound = STANDARD.encode([0_u8, 16].repeat(2_400));
        if message.get("setup").is_some() {
            return vec![if self.refuses {
                json!({"error": {"message": "no such model"}})
            } else {
                json!({"setupComplete": {}})
            }];
        }
        if message["type"] == "session.update" {
            return vec![
                json!({"type": "session.created"}),
                json!({"type": "session.updated"}),
            ];
        }
        if message["realtimeInput"].get("activityEnd").is_some() {
            return vec![
                json!({"serverContent": {"inputTranscription": {"text": "내일 날씨는?"}}}),
                json!({"serverContent": {"modelTurn": {"parts": [{"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": sound}}]}}}),
                json!({"serverContent": {"outputTranscription": {"text": "맑습니다."}}}),
                json!({"serverContent": {"turnComplete": true}, "usageMetadata": {}}),
            ];
        }
        if message["type"] == "response.create" {
            return vec![
                json!({"type": "response.output_audio.delta", "delta": sound}),
                json!({"type": "response.output_audio_transcript.delta", "delta": "맑습니다."}),
                json!({"type": "response.done", "response": {"status": "completed"}}),
            ];
        }
        Vec::new()
    }
}

impl Host for Live {
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>> {
        self.memory.blob_read(blob, offset, length)
    }
    fn graph_search(&self, q: &str, k: &[String], l: u32) -> PackResult<Vec<GraphNode>> {
        self.memory.graph_search(q, k, l)
    }
    fn graph_node(&self, id: &str) -> PackResult<GraphNode> {
        self.memory.graph_node(id)
    }
    fn graph_neighbors(&self, id: &str, r: &[String], l: u32) -> PackResult<Subgraph> {
        self.memory.graph_neighbors(id, r, l)
    }
    fn document_open(&self, id: &str, stage: &str) -> PackResult<Blob> {
        self.memory.document_open(id, stage)
    }
    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse> {
        self.memory.http_fetch(request)
    }
    fn store_get(&self, key: &str) -> PackResult<Option<StoreEntry>> {
        self.memory.store_get(key)
    }
    fn store_scan(&self, p: &str, a: Option<&str>, l: u32) -> PackResult<Vec<StoreEntry>> {
        self.memory.store_scan(p, a, l)
    }
    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64> {
        self.memory.store_apply(operations)
    }
    fn model_complete(&self, request: &CompletionRequest) -> PackResult<Completion> {
        self.memory.model_complete(request)
    }
    fn cancelled(&self) -> bool {
        self.memory.cancelled()
    }
    fn progress(&self, permille: u32, message: &str) {
        self.memory.progress(permille, message);
    }
    fn log(&self, level: LogLevel, message: &str) {
        self.memory.log(level, message);
    }
    fn authorize(&self, effect: &EffectRequest) -> PackResult<Grant> {
        let mut grant = self.memory.authorize(effect)?;
        if let Some(time) = self.grant_ms {
            grant.expires_at_ms = self.request(json!({})).now_ms + time;
        }
        Ok(grant)
    }
    fn emit(&self, topic: &str, payload: &Value) -> PackResult<()> {
        self.memory.emit(topic, payload)
    }

    fn stream_open(&self, request: &StreamRequest) -> PackResult<StreamId> {
        lock(&self.wire).opened.push(request.clone());
        if self.unreachable {
            return Err(PackError::new(ErrorCode::Unavailable, "no network"));
        }
        assert_eq!(self.receipts()?.len(), 1, "the receipt comes first");
        Ok(StreamId(1))
    }

    /// Hands messages over in odd pieces, as a network does.
    fn stream_read(&self, _: StreamId, _: u32, _: u32) -> PackResult<Vec<u8>> {
        let mut wire = lock(&self.wire);
        let length = wire.waiting.len().min(777);
        Ok(wire.waiting.drain(..length).collect())
    }

    fn stream_write(&self, _: StreamId, bytes: &[u8]) -> PackResult<()> {
        let message = serde_json::from_slice(bytes)
            .map_err(|error| PackError::internal(error.to_string()))?;
        let answers = self.answer(&message);
        let mut wire = lock(&self.wire);
        wire.written.push(message);
        for answer in answers {
            wire.waiting.extend(answer.to_string().bytes());
        }
        Ok(())
    }

    fn stream_close(&self, _: StreamId) -> PackResult<()> {
        lock(&self.wire).closed += 1;
        Ok(())
    }
}

/// One second of a quiet tone at 8 kHz.
fn speech() -> Vec<u8> {
    let samples = (0..8_000).map(|at| ((f64::from(at) * 0.3).sin() * 8_000.0) as i16);
    let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let mut wav = b"RIFF".to_vec();
    wav.extend((data.len() as u32 + 36).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(8_000_u32.to_le_bytes());
    wav.extend(16_000_u32.to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    wav
}

/// The header of a PNG, which is all that the pack reads of it.
fn picture(width: u32, height: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png.extend(b"\x08\x02\0\0\0");
    png
}

fn asked(provider: &str) -> Value {
    json!({"provider": provider, "model": "live-model-1", "credential": "내 키", "text": "이 그림은 뭐야?", "instructions": "짧게 답해.", "seconds": 5})
}

fn refused<T>(result: PackResult<T>) -> PackError {
    match result {
        Ok(_) => PackError::internal("it was accepted"),
        Err(error) => error,
    }
}

fn ready() -> PackResult<Live> {
    let host = MemoryHost::for_pack::<CloudLive>()?
        .file("speech", "질문.wav", "audio/wav", &speech())
        .file("pictures", "표.png", "image/png", &picture(300, 200));
    Ok(Live::new(host))
}

#[test]
fn only_the_approved_content_goes_out() -> PackResult<()> {
    for (provider, rate) in [("gemini", 16_000_u64), ("openai", 24_000)] {
        let host = ready()?;
        let outcome = host.run(&host.request(asked(provider)))?;
        assert_eq!(outcome.output["reply"]["text"], "맑습니다.");
        assert_eq!(outcome.output["finished"], true);
        assert_eq!(outcome.files.len(), 1);
        let approved = host.memory.authorized();
        assert_eq!(approved.len(), 1);
        let most = approved[0].payload["max_bytes"].as_u64();
        let receipt = &outcome.output["receipt"];
        assert_eq!(receipt["sent_bytes"].as_u64(), most);
        assert_eq!(receipt["parts"], approved[0].payload["parts"]);
        assert_eq!(receipt["disclosure"], "disclosed_irrevocable");
        assert_eq!(receipt["parts"][3]["bytes"], rate * 2);
        assert_eq!(host.receipts()?, std::slice::from_ref(receipt));
        let wire = lock(&host.wire);
        assert_eq!((wire.opened.len(), wire.closed), (1, 1));
        assert_eq!(wire.opened[0].protocol, StreamProtocol::WebSocket);
        assert_eq!(wire.opened[0].credential.as_deref(), Some("내 키"));
        let origin = approved[0].payload["origin"].as_str().unwrap_or("?");
        assert!(wire.opened[0].address.starts_with(origin));
        let events = host.memory.events();
        assert!(events.iter().any(|(topic, _)| topic == "audio"));
    }
    Ok(())
}

/// Not one byte of content that has to stay here goes out, whatever carries it.
#[test]
fn what_has_to_stay_here_stays() -> PackResult<()> {
    let mut tried = 0;
    for provider in ["gemini", "openai"] {
        for confidentiality in [Confidentiality::LocalOnly, Confidentiality::Secret] {
            for place in 0..3 {
                let host = ready()?;
                let mut request = host.request(asked(provider));
                match place {
                    2 => request.label.confidentiality = confidentiality,
                    place => request.blobs[place].label.confidentiality = confidentiality,
                }
                assert_eq!(refused(host.run(&request)).code, ErrorCode::Denied);
                let wire = lock(&host.wire);
                assert!(wire.opened.is_empty() && wire.written.is_empty());
                assert!(host.memory.authorized().is_empty());
                assert!(host.receipts()?.is_empty());
                tried += 1;
            }
        }
    }
    assert_eq!(tried, 12);
    Ok(())
}

#[test]
fn only_covered_parts_of_a_screen_go_out() -> PackResult<()> {
    let region = |width: u32, height: u32, redacted: bool| json!([{"name": "표.png", "width": width, "height": height, "screen_width": 1000, "screen_height": 800, "redacted": redacted}]);
    for (regions, good) in [
        (region(300, 200, true), true),
        (region(300, 200, false), false),
        (region(1000, 800, true), false),
        (region(200, 100, true), false),
        (json!([]), false),
    ] {
        let host = ready()?;
        let mut input = asked("gemini");
        input["regions"] = regions.clone();
        let mut request = host.request(input);
        for blob in request
            .blobs
            .iter_mut()
            .filter(|blob| blob.slot == "pictures")
        {
            blob.label.integrity = Integrity::ScreenPixels;
        }
        let result = host.run(&request);
        assert_eq!(result.is_ok(), good, "{regions}");
        if !good {
            assert_eq!(refused(result).code, ErrorCode::Denied);
            assert!(lock(&host.wire).opened.is_empty());
        }
    }
    Ok(())
}

#[test]
fn receipts_tell_what_really_went_out() -> PackResult<()> {
    let mut host = ready()?;
    host.memory = host.memory.refusing();
    assert_eq!(
        refused(host.run(&host.request(asked("gemini")))).code,
        ErrorCode::Denied
    );
    assert!(host.receipts()?.is_empty() && lock(&host.wire).opened.is_empty());

    let mut host = ready()?;
    host.unreachable = true;
    assert_eq!(
        refused(host.run(&host.request(asked("openai")))).code,
        ErrorCode::Unavailable
    );
    assert_eq!(host.receipts()?[0]["disclosure"], "withheld");

    let mut host = ready()?;
    host.refuses = true;
    let error = refused(host.run(&host.request(asked("gemini"))));
    assert!(error.message.contains("no such model"));
    let receipt = &host.receipts()?[0];
    assert_eq!(receipt["disclosure"], "disclosed_irrevocable");
    assert_eq!(receipt["sent_bytes"], "짧게 답해.".len());

    let mut host = ready()?;
    host.grant_ms = Some(0);
    assert_eq!(
        refused(host.run(&host.request(asked("gemini")))).code,
        ErrorCode::Denied
    );
    assert!(lock(&host.wire).opened.is_empty());
    Ok(())
}
