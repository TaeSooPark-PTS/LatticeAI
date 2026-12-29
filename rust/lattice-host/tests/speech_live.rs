#![cfg(unix)]

#[path = "common/product_controls.rs"]
mod product_controls;
#[path = "common/turns.rs"]
mod turns;

use std::collections::BTreeSet;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::Method;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use lattice_agent::seam::interruptions::Interruptions;
use lattice_chat::publication::PublicationGate;
use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_host::gateway::speech::engine::{Connector, Pipes};
use lattice_host::gateway::speech::{router, SpeechServices, SpeechState, MOUNTED};
use lattice_inferd::asr::Recognizer;
use lattice_inferd::daemon::{serve, HeardModel, Limits, SpeechEngines};
use lattice_inferd::tts::Synthesizer;
use lattice_inferd::vad::{LevelDetector, SpeechDetector};
use lattice_ipc_proto::{read_frame, write_frame};
use lattice_retrieval::search_api::RetrievalApiState;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use product_controls::{product, request};

const KIM: &str = "kim@lattice.test";
const LEE: &str = "lee@lattice.test";
const PATIENCE: Duration = Duration::from_secs(20);
const CONTRACT: &str = include_str!("../../fixtures/openapi/speech.json");

struct Words(&'static str, Arc<AtomicU64>);

impl Recognizer for Words {
    fn longest(&self) -> usize {
        160_000
    }

    fn transcribe(&mut self, _: &[f32]) -> HarnessResult<String> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(self.0.into())
    }
}

/// Two seconds of sound for every sentence.
struct Tone;

impl Synthesizer for Tone {
    fn rate(&self) -> u32 {
        16_000
    }

    fn synthesize(
        &mut self,
        _: &str,
        _: &str,
        _: &dyn Fn() -> bool,
    ) -> HarnessResult<Option<Vec<f32>>> {
        Ok(Some(vec![0.4; 32_000]))
    }
}

#[derive(Clone, Default)]
struct Stubs(Arc<AtomicU64>);

impl SpeechEngines for Stubs {
    fn models(&self) -> Vec<HeardModel> {
        Vec::new()
    }

    fn detectors(&self, _: &str, count: usize) -> HarnessResult<Vec<Box<dyn SpeechDetector>>> {
        Ok((0..count)
            .map(|_| Box::new(LevelDetector::new(512, 40.0)) as Box<dyn SpeechDetector>)
            .collect())
    }

    fn recognizer(&self, model: &str, _: Option<&str>) -> HarnessResult<Box<dyn Recognizer>> {
        let words = match model {
            "stop" => "멈춰!",
            "chat" => "내일 날씨 알려 줘",
            "minutes" => "제가 내일까지 초안을 보내겠습니다.",
            _ => return Err(HarnessError::unsupported("no such recognizer")),
        };
        Ok(Box::new(Words(words, self.0.clone())))
    }

    fn synthesizer(&self, _: &str, _: usize) -> HarnessResult<Box<dyn Synthesizer>> {
        Ok(Box::new(Tone))
    }
}

/// Runs the speech process as a thread of the test.
struct InThread(Stubs);

impl Connector for InThread {
    fn connect(&self) -> HarnessResult<Pipes> {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        ours.set_nonblocking(true).expect("nonblocking");
        let engines = Arc::new(self.0.clone());
        let input = theirs.try_clone().expect("clone");
        std::thread::spawn(move || serve(input, theirs, engines, Limits::default()));
        let (reader, writer) = tokio::net::UnixStream::from_std(ours)
            .expect("stream")
            .into_split();
        Ok(Pipes {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: None,
        })
    }
}

/// A speech process that always has a next piece of sound, until it hears the person.
struct Chatter;

/// What a socket of Linux holds. All of it is ahead of the news that the person speaks.
const PIPE: usize = 212_992;

impl Connector for Chatter {
    fn connect(&self) -> HarnessResult<Pipes> {
        let (ours, theirs) = tokio::io::duplex(PIPE);
        let (mut asked, mut told) = tokio::io::split(theirs);
        let (reader, writer) = tokio::io::split(ours);
        let quiet = Arc::new(AtomicBool::new(false));
        let heard = Arc::clone(&quiet);
        tokio::spawn(async move {
            while let Ok(Some(frame)) = read_frame::<_, Value>(&mut asked).await {
                heard.fetch_or(frame["method"] == "sound", Ordering::SeqCst);
            }
        });
        tokio::spawn(async move {
            let sound = json!({"event": "sound", "audio_epoch": 0, "pcm": "AAAA"});
            while !quiet.load(Ordering::SeqCst) {
                write_frame(&mut told, &sound).await.expect("a piece");
            }
            let started = json!({"event": "speech_started", "audio_epoch": 1, "abort_epoch": 1});
            write_frame(&mut told, &started).await.expect("a word");
            std::future::pending::<()>().await;
        });
        Ok(Pipes {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: None,
        })
    }
}

struct Desk {
    router: Router,
    origin: String,
    tokens: Vec<String>,
    gate: Arc<PublicationGate>,
    interruptions: Interruptions,
    switch: AtomicKillSwitch,
    heard: Arc<AtomicU64>,
    _folder: tempfile::TempDir,
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

impl Desk {
    async fn new() -> Self {
        let stubs = Stubs::default();
        let heard = stubs.0.clone();
        Self::with(Arc::new(InThread(stubs)), heard).await
    }

    async fn with(connector: Arc<dyn Connector>, heard: Arc<AtomicU64>) -> Self {
        let folder = tempfile::tempdir().expect("folder");
        let (state, tokens) = product(folder.path(), &[KIM, LEE]);
        let retrieval = Arc::new(
            RetrievalApiState::new(
                Arc::clone(&state.auth),
                Some(Arc::clone(&state.store)),
                state.config.clone(),
            )
            .with_graph(state.graph.clone()),
        );
        let (gate, interruptions, switch) = (
            Arc::new(PublicationGate::default()),
            Interruptions::default(),
            AtomicKillSwitch::new(),
        );
        let speech = SpeechState::new(
            SpeechServices {
                auth: Arc::clone(&state.auth),
                retrieval,
                resolver: Arc::clone(&state.resolver) as _,
                graph: state.graph.clone(),
                publication: Arc::clone(&gate),
                interruptions: interruptions.clone(),
                switch: switch.clone(),
            },
            folder.path(),
        )
        .with_connector(connector);
        let router = router(speech);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let origin = listener.local_addr().expect("address").to_string();
        let served = router.clone();
        tokio::spawn(async move { axum::serve(listener, served).await });
        Self {
            router,
            origin,
            tokens,
            gate,
            interruptions,
            switch,
            heard,
            _folder: folder,
        }
    }

    async fn talk(&self, who: usize) -> Socket {
        let address = format!("ws://{}/api/speech/live", self.origin);
        let mut request = address.into_client_request().expect("request");
        let token = format!("Bearer {}", self.tokens[who]);
        request
            .headers_mut()
            .insert("authorization", token.parse().expect("header"));
        tokio_tungstenite::connect_async(request)
            .await
            .expect("socket")
            .0
    }

    async fn call(&self, who: usize, method: Method, path: &str, body: Value) -> (u16, Value) {
        let token = &self.tokens[who];
        let (status, _, answer) = request(&self.router, method, path, token, None, body).await;
        (status.as_u16(), answer)
    }
}

async fn say(socket: &mut Socket, message: Value) {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .expect("send");
}

/// Sends `frames` pieces of 10 ms.
async fn sound(socket: &mut Socket, source: u8, level: i16, frames: usize) {
    for _ in 0..frames {
        let mut bytes = vec![source];
        bytes.extend([level; 160].into_iter().flat_map(i16::to_le_bytes));
        socket
            .send(Message::Binary(bytes.into()))
            .await
            .expect("send");
    }
}

async fn next(socket: &mut Socket) -> Message {
    tokio::time::timeout(PATIENCE, socket.next())
        .await
        .expect("in time")
        .expect("open")
        .expect("message")
}

async fn event(socket: &mut Socket, name: &str) -> Value {
    loop {
        if let Message::Text(text) = next(socket).await {
            let value: Value = serde_json::from_str(&text).expect("json");
            assert!(
                value["event"] != "failed" || name == "failed",
                "{value} while waiting for {name}"
            );
            if value["event"] == name {
                return value;
            }
        }
    }
}

async fn is_sound(socket: &mut Socket) -> u64 {
    loop {
        if let Message::Binary(bytes) = next(socket).await {
            return u64::from_le_bytes(bytes[..8].try_into().expect("epoch"));
        }
    }
}

fn listen(recognizer: &str) -> Value {
    json!({
        "type": "listen", "activity": "level", "recognizer": recognizer,
        "language": "ko", "echo": "system",
    })
}

fn speak(answer: &str, conversation: &str) -> Value {
    json!({
        "type": "speak", "answer": answer, "conversation_id": conversation, "synthesizer": "tone",
        "text": "One. Two.", "language": "en", "rate": 16_000,
    })
}

#[test]
fn the_contract_names_every_route() {
    let contract: Value = serde_json::from_str(CONTRACT).expect("contract");
    let written: BTreeSet<(String, String)> = contract["paths"]
        .as_object()
        .expect("paths")
        .iter()
        .flat_map(|(path, methods)| {
            let path = path.replace('{', ":").replace('}', "");
            let methods = methods.as_object().expect("methods").keys();
            methods.map(move |method| (method.to_uppercase(), path.clone()))
        })
        .collect();
    let mounted: BTreeSet<_> = MOUNTED
        .iter()
        .map(|(method, path)| ((*method).to_owned(), (*path).to_owned()))
        .collect();
    assert_eq!(written, mounted);
}

#[tokio::test(flavor = "multi_thread")]
async fn speaking_silences_the_voice_and_stops_the_work() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let mut socket = desk.talk(0).await;
    say(&mut socket, listen("chat")).await;
    event(&mut socket, "done").await;
    say(&mut socket, speak("a", "c1")).await;
    let before = is_sound(&mut socket).await;
    let (mine, other) = (
        desk.interruptions.ticket(Some(KIM)),
        desk.interruptions.ticket(Some(LEE)),
    );
    let began = Instant::now();
    sound(&mut socket, 0, 9_000, 40).await;
    let started = event(&mut socket, "speech_started").await;
    assert!(began.elapsed() < Duration::from_millis(500));
    assert!(started["audio_epoch"].as_u64().expect("epoch") > before);
    assert!(mine.is_over() && !other.is_over() && desk.switch.engaged());
    sound(&mut socket, 0, 0, 120).await;
    let segment = event(&mut socket, "segment").await;
    assert_eq!(segment["command"]["command"], "say");
    assert!(!desk.switch.engaged(), "words that are no command let go");

    say(&mut socket, listen("stop")).await;
    event(&mut socket, "done").await;
    sound(&mut socket, 0, 9_000, 40).await;
    sound(&mut socket, 0, 0, 120).await;
    event(&mut socket, "stopped").await;
    assert!(desk.switch.engaged());
    say(&mut socket, json!({"type": "go_on"})).await;
    event(&mut socket, "released").await;
    assert!(!desk.switch.engaged());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_is_heard_over_a_voice_that_never_pauses() {
    let _turn = turns::take().await;
    let desk = Desk::with(Arc::new(Chatter), Arc::default()).await;
    let mut socket = desk.talk(0).await;
    say(&mut socket, listen("chat")).await;
    is_sound(&mut socket).await;
    sound(&mut socket, 0, 9_000, 1).await;
    let began = Instant::now();
    event(&mut socket, "speech_started").await;
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_by_hand_turns_the_microphone_off() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let mut socket = desk.talk(0).await;
    say(&mut socket, listen("chat")).await;
    event(&mut socket, "done").await;
    sound(&mut socket, 0, 0, 5).await;
    let lit = async {
        while !desk.switch.activity().shown().microphone {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, lit).await.expect("a light");
    desk.switch.engage("stopped by a person");
    let off = event(&mut socket, "deafened").await;
    assert_eq!(off["reason"], "stopped");
    let heard = desk.heard.load(Ordering::Relaxed);
    sound(&mut socket, 0, 9_000, 40).await;
    sound(&mut socket, 0, 0, 120).await;
    say(&mut socket, speak("a", "c1")).await;
    is_sound(&mut socket).await;
    assert_eq!(desk.heard.load(Ordering::Relaxed), heard);
    assert!(desk.switch.engaged(), "a word does not end the stop");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_by_hand_cuts_off_what_is_being_read() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let mut socket = desk.talk(0).await;
    for _ in 0..2 {
        say(&mut socket, speak("a", "c1")).await;
        is_sound(&mut socket).await;
        desk.switch.engage("stopped by a person");
        let hush = event(&mut socket, "hush").await;
        assert_eq!(hush["reason"], "stopped");
        let report = loop {
            match next(&mut socket).await {
                Message::Binary(_) => panic!("a sound after the stop"),
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text).expect("json");
                    if value["event"] == "revoke" {
                        break value;
                    }
                }
                _ => {}
            }
        };
        assert_eq!(report["reason"], "stopped");
        desk.switch.reset();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_conversation_is_silent_at_once() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let mut socket = desk.talk(0).await;
    for round in 0..3 {
        say(&mut socket, speak("a", "c1")).await;
        is_sound(&mut socket).await;
        let revoked = Instant::now();
        desk.gate
            .revoke(&PublicationGate::conversation_scope(Some(KIM), "c1"));
        let mut last = Duration::ZERO;
        let report = loop {
            match next(&mut socket).await {
                Message::Binary(_) => last = revoked.elapsed(),
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text).expect("json");
                    if value["event"] == "revoke" {
                        break value;
                    }
                }
                _ => {}
            }
        };
        assert!(last < Duration::from_millis(80), "round {round}: {last:?}");
        assert_eq!(report["reason"], "scope_revoked");
        assert_eq!(report["receipts"][0]["disclosure"], "disclosed_irrevocable");
    }
    say(&mut socket, speak("b", "c2")).await;
    is_sound(&mut socket).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_meeting_is_written_down_reused_and_put_into_the_graph() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let mut socket = desk.talk(0).await;
    let start = json!({
        "type": "meeting_start", "id": "m1", "title": "주간 회의",
        "started_at": "2026-12-24T10:00:00+09:00", "activity": "level",
        "recognizer": "minutes", "language": "ko",
    });
    for _ in 0..2 {
        say(&mut socket, start.clone()).await;
        event(&mut socket, "done").await;
        sound(&mut socket, 1, 9_000, 100).await;
        sound(&mut socket, 1, 0, 150).await;
        say(&mut socket, json!({"type": "meeting_end"})).await;
        let ended = event(&mut socket, "meeting_ended").await;
        assert!(ended.get("graph").is_none());
    }
    assert_eq!(
        desk.heard.load(Ordering::SeqCst),
        1,
        "the second hearing needed no model"
    );

    let (_, listed) = desk
        .call(0, Method::GET, "/api/speech/meetings", Value::Null)
        .await;
    assert_eq!(listed["meetings"][0]["segments"], 1);
    let (_, foreign) = desk
        .call(1, Method::GET, "/api/speech/meetings", Value::Null)
        .await;
    assert_eq!(foreign["meetings"], json!([]));
    let path = "/api/speech/meetings/m1";
    assert_eq!(desk.call(1, Method::GET, path, Value::Null).await.0, 404);
    let (_, notes) = desk.call(0, Method::GET, path, Value::Null).await;
    let action = &notes["actions"][0];
    assert_eq!(action["due"]["on"], "2026-12-25");
    assert_eq!(
        action["evidence"][0]["start_ms"],
        notes["segments"][0]["start_ms"]
    );

    let graph = "/api/speech/meetings/m1/graph";
    let choice = json!({"actions": [action["id"]]});
    let (status, written) = desk.call(0, Method::POST, graph, choice).await;
    assert_eq!((status, &written["actions"]), (200, &json!(1)), "{written}");
    let (_, notes) = desk.call(0, Method::GET, path, Value::Null).await;
    assert_eq!(notes["meeting"]["in_graph"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_words_are_kept_when_the_screen_goes_away() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let mut socket = desk.talk(0).await;
    say(
        &mut socket,
        json!({
            "type": "meeting_start", "id": "m2", "title": "짧은 회의",
            "started_at": "2026-12-24T10:00:00+09:00", "activity": "level",
            "recognizer": "minutes",
        }),
    )
    .await;
    event(&mut socket, "done").await;
    sound(&mut socket, 1, 9_000, 100).await;
    socket.close(None).await.expect("close");
    let until = Instant::now() + PATIENCE;
    loop {
        let path = "/api/speech/meetings/m2";
        let (_, notes) = desk.call(0, Method::GET, path, Value::Null).await;
        if notes["meeting"]["ended"] == true {
            assert_eq!(notes["meeting"]["segments"], 1);
            return;
        }
        assert!(Instant::now() < until, "{notes}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn strangers_and_other_sites_cannot_open_the_socket() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let address = format!("ws://{}/api/speech/live", desk.origin);
    let plain = address.as_str().into_client_request().expect("request");
    assert!(tokio_tungstenite::connect_async(plain).await.is_err());
    let mut foreign = address.into_client_request().expect("request");
    let cookie = format!("lattice_session={}", desk.tokens[0]);
    foreign
        .headers_mut()
        .insert("cookie", cookie.parse().expect("header"));
    foreign
        .headers_mut()
        .insert("origin", "https://evil.example".parse().expect("header"));
    let refused = tokio_tungstenite::connect_async(foreign)
        .await
        .expect_err("refused")
        .to_string();
    assert!(
        refused.contains("403") || refused.contains("401"),
        "{refused}"
    );
}

#[tokio::test]
async fn only_an_admin_installs_models_and_terms_come_first() {
    let _turn = turns::take().await;
    let desk = Desk::new().await;
    let path = "/api/speech/models/whisper-base";
    let (status, _) = desk.call(0, Method::POST, path, json!({})).await;
    assert_eq!(status, 403);
    let (status, models) = desk
        .call(0, Method::GET, "/api/speech/models", Value::Null)
        .await;
    assert_eq!((status, &models["available"]), (200, &json!(true)));
}
