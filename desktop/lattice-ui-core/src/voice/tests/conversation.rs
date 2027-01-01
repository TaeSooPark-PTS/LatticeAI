use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver, Sender, UnboundedReceiver};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use super::super::*;
use crate::discovery::Host;
use crate::gateway::{Gateway, GatewayError};
use crate::i18n::Language;

/// Writes down what a speaker was told to do.
#[derive(Clone, Default)]
struct Notes(Arc<Mutex<Vec<String>>>);

impl Notes {
    fn add(&self, note: String) {
        self.0.lock().unwrap().push(note);
    }

    fn taken(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl Speaker for Notes {
    fn rate(&self) -> u32 {
        48_000
    }

    fn play(&self, samples: &[i16]) {
        self.add(format!("play {samples:?}"));
    }

    fn cut(&self) {
        self.add("cut".into());
    }

    fn hold(&self, held: bool) {
        self.add(format!("hold {held}"));
    }
}

type Server = WebSocketStream<TcpStream>;

struct Talk {
    host: Server,
    notes: Notes,
    input: Sender<Input>,
    wishes: Sender<Wish>,
    news: UnboundedReceiver<News>,
    ended: JoinHandle<Result<(), Trouble>>,
}

fn choice(tells_speech: bool) -> Choice {
    Choice {
        activity: "silero".into(),
        recognizer: "whisper".into(),
        synthesizer: Some("voice".into()),
        tells_speech,
    }
}

fn sound(cancellation: Cancellation, notes: &Notes, input: Receiver<Input>) -> Sound {
    Sound {
        input,
        cancellation,
        speaker: Some(Box::new(notes.clone())),
    }
}

async fn begin(cancellation: Cancellation, tells_speech: bool) -> Talk {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let accepted = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        tokio_tungstenite::accept_async(stream).await.unwrap()
    });
    let gateway = Gateway::new(Host::new(&origin, Some("tok-1")).unwrap()).unwrap();
    let link = Link::open(&gateway).await.unwrap();
    let host = accepted.await.unwrap();
    let notes = Notes::default();
    let (input, pieces) = channel(8);
    let (wishes, wished) = channel(8);
    let (tell, news) = unbounded_channel();
    let sound = sound(cancellation, &notes, pieces);
    let choice = choice(tells_speech);
    let ended = tokio::spawn(converse(
        link,
        sound,
        choice,
        Language::Korean,
        wished,
        tell,
    ));
    Talk {
        host,
        notes,
        input,
        wishes,
        news,
        ended,
    }
}

impl Talk {
    async fn asked(&mut self) -> Value {
        match self.host.next().await.unwrap().unwrap() {
            Message::Text(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    async fn tell(&mut self, event: Value) {
        self.host
            .send(Message::text(event.to_string()))
            .await
            .unwrap();
    }

    async fn plays(&mut self, epoch: u64, sample: i16) {
        let mut bytes = epoch.to_le_bytes().to_vec();
        bytes.extend(sample.to_le_bytes());
        self.host.send(Message::binary(bytes)).await.unwrap();
    }
}

#[tokio::test]
async fn without_proof_only_the_key_lets_sound_out() {
    let mut talk = begin(Cancellation::Requested, true).await;
    assert_eq!(talk.asked().await["echo"], "push_to_talk");
    let piece = |sample| Input::Piece(vec![sample; FRAME]);
    talk.input.send(piece(1)).await.unwrap();
    while talk.input.capacity() < 8 {
        tokio::task::yield_now().await;
    }
    talk.wishes.send(Wish::TalkKey(true)).await.unwrap();
    assert_eq!(
        talk.asked().await,
        json!({"type": "talk_key", "down": true})
    );
    talk.input.send(piece(2)).await.unwrap();
    let Message::Binary(sent) = talk.host.next().await.unwrap().unwrap() else {
        panic!("sound");
    };
    assert_eq!(sent.len(), 1 + 2 * FRAME);
    assert_eq!(sent[..3], [0, 2, 0], "only what was said with the key held");
    talk.wishes.send(Wish::TalkKey(false)).await.unwrap();
    assert_eq!(
        talk.asked().await,
        json!({"type": "talk_key", "down": false})
    );
    drop(talk.wishes);
    assert_eq!(talk.ended.await.unwrap(), Ok(()));
}

#[tokio::test]
async fn hands_free_needs_cancellation_and_a_model_that_knows_speech() {
    for (cancellation, tells_speech, echo) in [
        (Cancellation::Confirmed, true, "system"),
        (Cancellation::Confirmed, false, "push_to_talk"),
        (Cancellation::None, true, "push_to_talk"),
    ] {
        let mut talk = begin(cancellation, tells_speech).await;
        assert_eq!(talk.asked().await["echo"], echo);
    }
}

#[tokio::test]
async fn an_interruption_silences_what_is_older() {
    let mut talk = begin(Cancellation::Confirmed, true).await;
    let _ = talk.asked().await;
    talk.tell(json!({"event": "done", "what": "listen"})).await;
    assert_eq!(talk.news.recv().await, Some(News::On(Echo::System)));
    let speak = Wish::Speak {
        text: "**답**".into(),
        conversation: Some("c".into()),
    };
    talk.wishes.send(speak).await.unwrap();
    let asked = talk.asked().await;
    assert_eq!(
        (&asked["text"], &asked["rate"]),
        (&json!("답"), &json!(48_000))
    );
    talk.plays(1, 5).await;
    talk.tell(json!({"event": "speech_suspected"})).await;
    talk.tell(json!({"event": "speech_started", "audio_epoch": 2}))
        .await;
    talk.plays(1, 6).await;
    talk.plays(2, 7).await;
    talk.tell(json!({"event": "partial", "stable": "안", "tentative": "녕"}))
        .await;
    talk.tell(json!({"event": "segment", "text": " 안녕 ", "command": {"command": "say"}}))
        .await;
    talk.tell(json!({"event": "segment", "text": "그만", "command": {"command": "stop"}}))
        .await;
    talk.tell(json!({"event": "stopped"})).await;
    let mut news = Vec::new();
    for _ in 0..4 {
        news.push(talk.news.recv().await.unwrap());
    }
    assert_eq!(
        news,
        [
            News::Hearing(true),
            News::Partial("안녕".into()),
            News::Said("안녕".into()),
            News::Stopped(true)
        ]
    );
    assert_eq!(
        talk.notes.taken(),
        ["play [5]", "hold true", "cut", "play [7]"]
    );
}

#[tokio::test]
async fn a_conversation_says_why_it_ended() {
    for (event, trouble) in [
        (json!({"event": "failed", "what": "listen"}), Trouble::Start),
        (
            json!({"event": "deafened", "reason": "stopped"}),
            Trouble::Deafened,
        ),
        (
            json!({"event": "ended", "unexpected": true}),
            Trouble::HungUp,
        ),
    ] {
        let mut talk = begin(Cancellation::None, false).await;
        talk.tell(event).await;
        assert_eq!(talk.ended.await.unwrap(), Err(trouble));
    }
    let talk = begin(Cancellation::None, false).await;
    talk.input.send(Input::Lost).await.unwrap();
    assert_eq!(talk.ended.await.unwrap(), Err(Trouble::Lost));
}

#[tokio::test]
async fn a_host_that_does_not_speak_the_protocol_is_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let served = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = stream.read(&mut [0; 4096]).await.unwrap();
        let answer = "HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\n\
            upgrade: websocket\r\nsec-websocket-accept: wrong\r\n\r\n";
        stream.write_all(answer.as_bytes()).await.unwrap();
    });
    let gateway = Gateway::new(Host::new(&origin, None).unwrap()).unwrap();
    let refused = Link::open(&gateway).await.err();
    assert_eq!(refused, Some(GatewayError::Malformed));
    served.await.unwrap();
}

#[tokio::test]
async fn the_meter_moves_only_for_sound_that_leaves() {
    let mut talk = begin(Cancellation::None, true).await;
    let _ = talk.asked().await;
    for down in [false, true] {
        talk.wishes.send(Wish::TalkKey(down)).await.unwrap();
        if down {
            let _ = talk.asked().await;
        }
        for _ in 0..10 {
            let loud = Input::Piece(vec![i16::MIN; FRAME]);
            talk.input.send(loud).await.unwrap();
        }
    }
    assert_eq!(talk.news.recv().await, Some(News::Level(LOUDEST)));
    drop(talk.wishes);
    talk.ended.await.unwrap().unwrap();
    assert_eq!(talk.news.recv().await, None);
}
