//! One conversation by voice: a socket to the screen on one side, the speech process on the other.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lattice_chat::publication::{PublicationGate, PublicationPermit, Revoked};
use lattice_control_core::activity::{Activity, Doing, Underway};
use lattice_inferd::barge::EchoControl;
use lattice_inferd::daemon::{Attend, Listen, Speak};
use lattice_inferd::meeting::Segment;
use serde::Deserialize;
use serde_json::{json, Value};

use super::brake::Brake;
use super::engine::Engine;
use super::meetings::Notebook;
use super::Access;

/// How often the right to be heard is checked while nothing else happens.
const LOOK: Duration = Duration::from_millis(25);
/// How long a check of the account counts for sound that piled up. One piece lasts 10 ms, so a
/// voice at its usual pace is checked for every piece.
const FRESH: Duration = Duration::from_millis(5);
/// How long the last words of a meeting may take after the screen is gone.
const LAST_WORDS: Duration = Duration::from_secs(120);
const MOST_TEXT_CHARS: usize = 20_000;
const MOST_GRANTS: usize = 64;
const DOMAIN: &str = "session";
/// One second of 16 kHz sound, and the byte that names its source.
const MOST_SOUND_BYTES: usize = 32_001;
/// The first byte of sound that other programs play.
const SYSTEM_SOUND: u8 = 2;

/// What the screen asks for.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Ask {
    Listen {
        activity: String,
        #[serde(default)]
        recognizer: Option<String>,
        #[serde(default)]
        language: Option<String>,
        echo: EchoControl,
    },
    TalkKey {
        down: bool,
    },
    Deafen,
    /// Text that this person may read, to be heard as long as they may.
    Speak {
        answer: String,
        #[serde(default)]
        conversation_id: Option<String>,
        synthesizer: String,
        #[serde(default)]
        voice: usize,
        text: String,
        language: String,
        rate: u32,
    },
    Silence,
    /// Lets new work begin after it was stopped.
    GoOn,
    MeetingStart {
        id: String,
        title: String,
        started_at: String,
        activity: String,
        recognizer: String,
        #[serde(default)]
        language: Option<String>,
    },
    MeetingEnd,
}

/// The call for a piece of sound. Its first byte tells where it comes from.
fn sound_call(source: u8, pcm: &str) -> Option<(&'static str, Value)> {
    let source = match source {
        0 => return Some(("sound", json!({ "pcm": pcm }))),
        1 => "microphone",
        SYSTEM_SOUND => "system",
        _ => return None,
    };
    Some(("meeting_sound", json!({"source": source, "pcm": pcm})))
}

/// What allows the answers of one conversation to be heard.
struct Grant {
    name: String,
    permit: PublicationPermit,
}

/// Why a call was made, for its answer.
enum Purpose {
    Other(&'static str),
    Revoke(&'static str),
}

struct Session {
    engine: Engine,
    brake: Brake,
    /// Whether the stop by hand was already seen. Only what was read before it is cut off.
    pulled: bool,
    access: Access,
    /// When the account was last found to be allowed.
    checked: Option<Instant>,
    gate: Arc<PublicationGate>,
    notebook: Notebook,
    /// By conversation. Text without one has an empty name.
    grants: HashMap<String, Grant>,
    granted: u64,
    waiting: HashMap<u64, Purpose>,
    /// Sound that belongs to an older generation than this is not passed on.
    generation: u64,
    /// Set from a revocation until the process names the next generation.
    muted: bool,
    meeting: Option<String>,
    activity: Activity,
    /// Shows that somebody is listened to, from the first sound to the last.
    listening: Option<Underway>,
}

type Told = Result<(), axum::Error>;

async fn tell(socket: &mut WebSocket, message: &Value) -> Told {
    socket.send(Message::Text(message.to_string().into())).await
}

fn failed(what: &str, reason: impl std::fmt::Display) -> Value {
    json!({"event": "failed", "what": what, "reason": reason.to_string()})
}

/// Everything that a session needs from the application.
pub(super) struct Parts {
    pub engine: Engine,
    pub brake: Brake,
    pub access: Access,
    pub gate: Arc<PublicationGate>,
    pub notebook: Notebook,
}

pub(super) async fn run(mut socket: WebSocket, parts: Parts) {
    let Parts {
        engine,
        brake,
        access,
        gate,
        notebook,
    } = parts;
    let mut session = Session {
        activity: brake.activity().clone(),
        listening: None,
        engine,
        pulled: brake.is_pulled_by_hand(),
        brake,
        access,
        checked: None,
        gate,
        notebook,
        grants: HashMap::new(),
        granted: 0,
        waiting: HashMap::new(),
        generation: 0,
        muted: false,
        meeting: None,
    };
    if let Err(error) = session.serve(&mut socket).await {
        tracing::debug!("a voice session ended: {error}");
    }
    if !session.brake.is_stopped() {
        session.brake.release();
    }
    session.listening = None;
    session.finish_meeting().await;
}

impl Session {
    async fn serve(&mut self, socket: &mut WebSocket) -> Told {
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                // WHY: a voice that is read aloud always has a next frame, and the person must be heard over it.
                biased;
                _ = look.tick() => self.look(socket).await?,
                message = socket.recv() => match message {
                    None | Some(Ok(Message::Close(_))) => return Ok(()),
                    Some(Err(error)) => return Err(error),
                    Some(Ok(Message::Binary(bytes))) => self.sound(&bytes).await,
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<Ask>(&text) {
                            Ok(ask) => self.ask(ask, socket).await?,
                            Err(error) => tell(socket, &failed("message", error)).await?,
                        }
                    }
                    Some(Ok(_)) => {}
                },
                frame = self.engine.frame() => match frame {
                    Some(frame) => self.heard(frame, socket).await?,
                    None => self.process_ended(socket).await?,
                },
            }
        }
    }

    async fn look(&mut self, socket: &mut WebSocket) -> Told {
        if self
            .brake
            .deadline()
            .is_some_and(|until| until <= Instant::now())
        {
            self.go_on(socket).await?;
        }
        if self.listening.is_some() && self.brake.is_pulled_by_hand() {
            self.deafen().await;
            tell(socket, &json!({"event": "deafened", "reason": "stopped"})).await?;
        }
        let by_hand = self.brake.is_pulled_by_hand();
        let just_pulled = by_hand && !self.pulled;
        self.pulled = by_hand;
        if self.grants.is_empty() {
            return Ok(());
        }
        if just_pulled {
            return self.hush("stopped", socket).await;
        }
        match self.check() {
            Ok(()) => Ok(()),
            Err(revoked) => self.revoke(revoked, socket).await,
        }
    }

    /// Whether everything that is being read aloud may still be heard.
    fn check(&mut self) -> Result<(), Revoked> {
        self.checked = None;
        self.access.check()?;
        self.checked = Some(Instant::now());
        self.check_grants()
    }

    /// [`Session::check`] for one piece of sound. The account is not read again for every piece
    /// of a pile, because what the person says waits behind it.
    fn check_piece(&mut self) -> Result<(), Revoked> {
        match self.checked {
            Some(at) if at.elapsed() < FRESH => self.check_grants(),
            _ => self.check(),
        }
    }

    fn check_grants(&self) -> Result<(), Revoked> {
        self.grants
            .values()
            .try_for_each(|grant| grant.permit.check())
    }

    /// Silences the voice at once. What is still allowed has to be asked for again.
    async fn revoke(&mut self, revoked: Revoked, socket: &mut WebSocket) -> Told {
        self.hush(revoked.as_str(), socket).await
    }

    async fn hush(&mut self, reason: &'static str, socket: &mut WebSocket) -> Told {
        self.muted = true;
        for grant in std::mem::take(&mut self.grants).into_values() {
            let params = json!({"grant": grant.name, "reason": reason});
            if let Ok(id) = self.engine.call("revoke", params).await {
                self.waiting.insert(id, Purpose::Revoke(reason));
            }
        }
        tell(socket, &json!({"event": "hush", "reason": reason})).await
    }

    async fn call(
        &mut self,
        method: &'static str,
        params: Value,
        socket: &mut WebSocket,
    ) -> Result<bool, axum::Error> {
        match self.engine.call(method, params).await {
            Ok(id) => {
                self.waiting.insert(id, Purpose::Other(method));
                Ok(true)
            }
            Err(error) => {
                tell(socket, &failed(method, error)).await?;
                Ok(false)
            }
        }
    }

    async fn go_on(&mut self, socket: &mut WebSocket) -> Told {
        if let Some(epoch) = self.brake.release() {
            self.engine
                .tell("release", json!({ "abort_epoch": epoch }))
                .await;
        }
        tell(socket, &json!({"event": "released"})).await
    }

    async fn deafen(&mut self) {
        self.listening = None;
        self.engine.tell("deafen", Value::Null).await;
    }

    async fn sound(&mut self, bytes: &[u8]) {
        if bytes.len() > MOST_SOUND_BYTES || self.brake.is_pulled_by_hand() {
            return;
        }
        let Some((source, rest)) = bytes.split_first() else {
            return;
        };
        if let Some((method, params)) = sound_call(*source, &STANDARD.encode(rest)) {
            if method == "sound" || self.meeting.is_some() {
                if *source != SYSTEM_SOUND && self.listening.is_none() {
                    self.listening = Some(self.activity.begin(Doing::Microphone));
                }
                self.engine.tell(method, params).await;
            }
        }
    }

    async fn ask(&mut self, ask: Ask, socket: &mut WebSocket) -> Told {
        match ask {
            Ask::Listen {
                activity,
                recognizer,
                language,
                echo,
            } => {
                let listen = Listen {
                    domain: DOMAIN.into(),
                    activity,
                    recognizer,
                    language,
                    echo,
                };
                self.call("listen", json!(listen), socket).await?;
            }
            Ask::TalkKey { down } => self.engine.tell("talk_key", json!({ "down": down })).await,
            Ask::Deafen => self.deafen().await,
            Ask::Silence => {
                self.grants.clear();
                if self.engine.is_running() {
                    self.muted = true;
                    let params = json!({"reason": "silenced"});
                    if let Ok(id) = self.engine.call("revoke", params).await {
                        self.waiting.insert(id, Purpose::Revoke("silenced"));
                    }
                }
            }
            Ask::GoOn => self.go_on(socket).await?,
            Ask::Speak {
                answer,
                conversation_id,
                synthesizer,
                voice,
                text,
                language,
                rate,
            } => {
                let grant = match self.permit(conversation_id.unwrap_or_default()) {
                    Ok(grant) => grant,
                    Err(revoked) => {
                        return tell(socket, &failed("speak", revoked)).await;
                    }
                };
                if text.chars().count() > MOST_TEXT_CHARS {
                    return tell(socket, &failed("speak", "the text is too long")).await;
                }
                let speak = Speak {
                    domain: DOMAIN.into(),
                    synthesizer,
                    voice,
                    answer,
                    grant,
                    text,
                    language,
                    rate,
                };
                self.call("speak", json!(speak), socket).await?;
            }
            Ask::MeetingStart {
                id,
                title,
                started_at,
                activity,
                recognizer,
                language,
            } => {
                if self.meeting.is_some() {
                    return tell(socket, &failed("meeting_start", "a meeting is running")).await;
                }
                let known = match self.notebook.begin(&id, &title, &started_at).await {
                    Ok(known) => known,
                    Err(error) => {
                        return tell(socket, &failed("meeting_start", error)).await;
                    }
                };
                let attend = Attend {
                    domain: DOMAIN.into(),
                    activity,
                    recognizer,
                    language,
                    meeting: self.notebook.meeting(&id, &title, &started_at, None),
                    known,
                };
                if self.call("meeting_start", json!(attend), socket).await? {
                    self.meeting = Some(id);
                }
            }
            Ask::MeetingEnd => {
                self.listening = None;
                self.engine.tell("meeting_end", json!({})).await;
            }
        }
        Ok(())
    }

    /// The grant to be heard under what this person may read now.
    fn permit(&mut self, conversation: String) -> Result<String, Revoked> {
        self.access.check()?;
        if let Some(grant) = self.grants.get(&conversation) {
            grant.permit.check()?;
            return Ok(grant.name.clone());
        }
        if self.grants.len() >= MOST_GRANTS {
            return Err(Revoked::Unverifiable);
        }
        let user = self.access.user();
        let mut scopes = vec![
            PublicationGate::workspace_scope(self.access.workspace()),
            PublicationGate::user_scope(user),
        ];
        if !conversation.is_empty() {
            scopes.push(PublicationGate::conversation_scope(user, &conversation));
        }
        let permit = self.gate.permit(&scopes)?;
        self.granted += 1;
        let name = format!("grant-{}", self.granted);
        let grant = Grant {
            name: name.clone(),
            permit,
        };
        self.grants.insert(conversation, grant);
        Ok(name)
    }

    async fn process_ended(&mut self, socket: &mut WebSocket) -> Told {
        let busy = self.meeting.take().is_some() || !self.waiting.is_empty();
        self.waiting.clear();
        self.grants.clear();
        self.generation = 0;
        self.muted = false;
        self.listening = None;
        if !self.brake.is_stopped() {
            self.brake.release();
        }
        tell(socket, &json!({"event": "ended", "unexpected": busy})).await
    }

    async fn answered(&mut self, id: u64, frame: Value, socket: &mut WebSocket) -> Told {
        let Some(purpose) = self.waiting.remove(&id) else {
            return Ok(());
        };
        match (purpose, frame.get("error")) {
            (Purpose::Revoke(reason), None) => {
                self.muted = false;
                let result = &frame["result"];
                self.generation = result["audio_epoch"].as_u64().unwrap_or(self.generation);
                let message = json!({
                    "event": "revoke", "reason": reason, "audio_epoch": self.generation,
                    "receipts": result["receipts"],
                });
                tell(socket, &message).await
            }
            (Purpose::Revoke(reason), Some(error)) => {
                // WHY: a process that does not answer to a revocation must not go on speaking.
                self.engine.end();
                tell(socket, &failed(reason, error)).await
            }
            (Purpose::Other(method), Some(error)) => {
                if method == "meeting_start" {
                    if let Some(meeting) = self.meeting.take() {
                        self.notebook.close(&meeting).await;
                    }
                }
                let error = error.as_str().unwrap_or("unknown");
                tell(socket, &failed(method, error)).await
            }
            (Purpose::Other(method), None) => {
                let message = json!({"event": "done", "what": method, "result": frame["result"]});
                tell(socket, &message).await
            }
        }
    }

    async fn heard(&mut self, mut frame: Value, socket: &mut WebSocket) -> Told {
        if let Some(id) = frame["id"].as_u64() {
            return self.answered(id, frame, socket).await;
        }
        match frame["event"].as_str().unwrap_or_default() {
            "sound" => {
                let epoch = frame["audio_epoch"].as_u64().unwrap_or(0);
                if self.muted || epoch < self.generation {
                    return Ok(());
                }
                if let Err(revoked) = self.check_piece() {
                    return self.revoke(revoked, socket).await;
                }
                let pcm = frame["pcm"].as_str().unwrap_or_default();
                if let Ok(pcm) = STANDARD.decode(pcm) {
                    let mut message = epoch.to_le_bytes().to_vec();
                    message.extend(pcm);
                    socket.send(Message::Binary(message.into())).await?;
                }
                return Ok(());
            }
            "speech_started" => {
                self.brake
                    .speech(frame["abort_epoch"].as_u64().unwrap_or(0));
                self.generation = frame["audio_epoch"].as_u64().unwrap_or(self.generation);
                self.grants.clear();
            }
            "speech_ended" => self.brake.quiet(),
            "segment" => {
                if frame["command"]["command"] == "stop" {
                    self.brake.stop();
                    tell(socket, &json!({"event": "stopped"})).await?;
                } else if self.brake.deadline().is_some() {
                    self.go_on(socket).await?;
                }
            }
            "meeting_segment" => {
                if let Err(error) = self.keep(&frame).await {
                    tell(socket, &failed("meeting", error)).await?;
                }
            }
            "meeting_ended" => {
                if let Some(meeting) = self.meeting.take() {
                    self.notebook.close(&meeting).await;
                }
                if let Some(frame) = frame.as_object_mut() {
                    frame.remove("graph");
                }
            }
            _ => {}
        }
        tell(socket, &frame).await
    }

    async fn keep(&self, frame: &Value) -> Result<(), String> {
        let meeting = frame["meeting"].as_str().unwrap_or_default();
        let segment: Segment =
            serde_json::from_value(frame["segment"].clone()).map_err(|error| error.to_string())?;
        self.notebook.keep(meeting, segment).await
    }

    /// Writes down what was still being said when the screen went away.
    async fn finish_meeting(&mut self) {
        let Some(meeting) = self.meeting.take() else {
            return;
        };
        self.engine.tell("meeting_end", json!({})).await;
        let rest = async {
            while let Some(frame) = self.engine.frame().await {
                match frame["event"].as_str() {
                    Some("meeting_segment") => {
                        if let Err(error) = self.keep(&frame).await {
                            tracing::warn!("the last words of a meeting were not kept: {error}");
                        }
                    }
                    Some("meeting_ended") => return,
                    _ => {}
                }
            }
        };
        if tokio::time::timeout(LAST_WORDS, rest).await.is_err() {
            tracing::warn!("the last words of a meeting took too long");
        }
        self.notebook.close(&meeting).await;
    }
}
