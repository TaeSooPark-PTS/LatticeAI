//! WebSockets that leave this machine.
//!
//! A socket passes the same steps as a request when it opens, and each of its
//! messages is searched, charged and recorded before it is sent.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use reqwest::header::{
    HeaderValue, CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_EXTENSIONS, SEC_WEBSOCKET_KEY,
    SEC_WEBSOCKET_PROTOCOL, SEC_WEBSOCKET_VERSION, UPGRADE,
};
use reqwest::{Method, Response, StatusCode};
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::WebSocketStream;

use super::inspect::{inspect_message, is_own, Source};
use super::open::GuardedStream;
use super::{Admitted, Carried, EgressAction, EgressEvent, OutboundProxy, Passage, Route, Subject};
use crate::client::Error;
use crate::egressd::Renewer;
use crate::fault::{Fault, FaultKind};
use crate::permit::EgressScope;
use crate::policy::{Reach, Refusal, Rule};

/// The longest header of a frame that a client sends.
const FRAME_HEADER: u64 = 14;
/// What pongs and the closing frame may use until the next renewal.
const CONTROL_BYTES: u64 = 4096;
const CONTROL_RENEWAL: Duration = Duration::from_secs(25);
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(30);

/// One message of a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocketMessage {
    Text(String),
    Binary(Vec<u8>),
}

/// An open WebSocket. It ends when permits are withdrawn.
///
/// Pings are answered while [`EgressSocket::next`] is awaited.
pub struct EgressSocket {
    stream: WebSocketStream<GuardedStream>,
    proxy: Arc<OutboundProxy>,
    renewer: Option<Renewer>,
    subject: Subject,
    scope: EgressScope,
    own: bool,
    renewed: Instant,
}

impl fmt::Debug for EgressSocket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EgressSocket")
            .field("origin", &self.scope.origin())
            .finish_non_exhaustive()
    }
}

impl OutboundProxy {
    pub(crate) async fn open_socket(
        self: Arc<Self>,
        mut passage: Passage,
    ) -> Result<EgressSocket, Error> {
        let subject = Subject::of(&passage);
        let readable = *passage.request.method() == Method::GET && passage.request.body().is_none();
        if !readable || !Rule::of(passage.shape.purpose).writes {
            let error = subject.denied(Refusal::Method).into();
            self.refused(&subject, &error).await;
            return Err(error);
        }
        let key = generate_key();
        let headers = passage.request.headers_mut();
        headers.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        headers.insert(UPGRADE, HeaderValue::from_static("websocket"));
        headers.insert(SEC_WEBSOCKET_VERSION, HeaderValue::from_static("13"));
        headers.insert(
            SEC_WEBSOCKET_KEY,
            HeaderValue::from_str(&key).map_err(|_| Error::Header)?,
        );
        headers.remove(SEC_WEBSOCKET_EXTENSIONS);
        let own = is_own(passage.shape.purpose, Reach::of_url(passage.request.url()));
        let limit = passage
            .request
            .timeout_mut()
            .take()
            .or(passage.shape.timeout)
            .unwrap_or(HANDSHAKE_LIMIT);
        passage.shape.timeout = None;
        passage.shape.read_timeout = None;
        passage.shape.upgrades = true;
        let scope = EgressScope::of(passage.shape.purpose, passage.request.url())
            .ok_or_else(|| subject.denied(Refusal::Host))?;
        let opened = tokio::time::timeout(limit, self.upgrade(passage, &key)).await;
        let (stream, renewer) =
            opened.map_err(|_| Fault::new(FaultKind::Timeout, "the server did not answer"))??;
        let mut socket = EgressSocket {
            stream: WebSocketStream::from_raw_socket(stream, Role::Client, None).await,
            proxy: self,
            renewer,
            subject,
            scope,
            own,
            renewed: Instant::now(),
        };
        socket.allow_control().await?;
        Ok(socket)
    }

    /// Opens the stream and checks that the server speaks WebSocket on it.
    async fn upgrade(&self, passage: Passage, key: &str) -> Result<Upgraded, Error> {
        let protocols = passage
            .request
            .headers()
            .contains_key(SEC_WEBSOCKET_PROTOCOL);
        let Admitted {
            call,
            permit,
            lease,
            held,
        } = self.admit(passage, Source::Caller).await?;
        match &self.route {
            Route::Daemon(daemon) => {
                let (response, tunnel) = daemon.tunnel(call, &permit, &lease).await?;
                accepted(&response, key, protocols)?;
                let tunnel = tunnel.ok_or_else(|| refused("the server gave no stream"))?;
                let renewer = Some(tunnel.renewer());
                Ok((GuardedStream::new(tunnel, held), renewer))
            }
            Route::Direct(dialer) => {
                let response = self.dial(dialer, call, &lease).await?;
                accepted(&response, key, protocols)?;
                let stream = tokio::select! {
                    biased;
                    () = lease.revoked() => return Err(Fault::revoked().into()),
                    stream = response.upgrade() => stream?,
                };
                Ok((GuardedStream::new(stream, held), None))
            }
        }
    }
}

type Upgraded = (GuardedStream, Option<Renewer>);

impl EgressSocket {
    /// Sends one message, declared with what it was made from.
    ///
    /// For a model provider the secrets in a JSON message are replaced. Any
    /// other message that holds a secret is refused, and the socket stays open.
    pub async fn send(&mut self, message: SocketMessage, carried: Carried) -> Result<(), Error> {
        let (message, redactions) = match self.judge(message, carried) {
            Ok(judged) => judged,
            Err(refusal) => {
                let error = self.subject.denied(refusal).into();
                self.proxy.refused(&self.subject, &error).await;
                return Err(error);
            }
        };
        let bytes = (message.len() as u64).saturating_add(FRAME_HEADER);
        let permit = self.proxy.extend(&self.scope, bytes).map_err(Fault::from)?;
        let event = EgressEvent {
            permit: Some(permit.id()),
            bytes,
            redactions,
            ..self
                .subject
                .event(&self.proxy, EgressAction::Send, "message".to_owned())
        };
        self.proxy
            .record(event)
            .await
            .map_err(|refusal| self.subject.denied(refusal))?;
        if let Some(renewer) = &self.renewer {
            renewer.renew(&permit).await?;
        }
        self.stream.get_ref().held().add_bytes(bytes);
        self.stream
            .send(message)
            .await
            .map_err(|error| failure(&error))
    }

    fn judge(&self, message: SocketMessage, carried: Carried) -> Result<(Message, usize), Refusal> {
        if carried.private_data && carried.tainted_input {
            return Err(Refusal::TaintedPrivate);
        }
        let purpose = self.scope.purpose();
        let content = match &message {
            SocketMessage::Text(text) => text.as_bytes(),
            SocketMessage::Binary(bytes) => bytes,
        };
        if content.len() as u64 > Rule::of(purpose).max_body {
            return Err(Refusal::BodySize);
        }
        let cleaned = if self.own {
            None
        } else {
            inspect_message(content, purpose, &self.proxy.vault)?
        };
        let redactions = cleaned.as_ref().map_or(0, |(_, count)| *count);
        let message = match (message, cleaned) {
            (SocketMessage::Text(text), None) => Message::text(text),
            (SocketMessage::Binary(bytes), None) => Message::binary(bytes),
            (SocketMessage::Text(_), Some((cleaned, _))) => {
                let text = String::from_utf8(cleaned).map_err(|_| Refusal::Unscannable)?;
                Message::text(text)
            }
            (SocketMessage::Binary(_), Some((cleaned, _))) => Message::binary(cleaned),
        };
        Ok((message, redactions))
    }

    /// The next message, or nothing once the socket is closed.
    pub async fn next(&mut self) -> Option<Result<SocketMessage, Error>> {
        loop {
            let due = CONTROL_RENEWAL.saturating_sub(self.renewed.elapsed());
            let arrived = tokio::select! {
                arrived = self.stream.next() => arrived?,
                () = tokio::time::sleep(due) => {
                    if let Err(error) = self.allow_control().await {
                        return Some(Err(error));
                    }
                    continue;
                }
            };
            match arrived {
                Ok(Message::Text(text)) => {
                    return Some(Ok(SocketMessage::Text(text.as_str().to_owned())));
                }
                Ok(Message::Binary(bytes)) => {
                    return Some(Ok(SocketMessage::Binary(bytes.to_vec())));
                }
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Close(_) | Message::Frame(_)) => {
                }
                Err(tungstenite::Error::ConnectionClosed) => return None,
                Err(error) => return Some(Err(failure(&error))),
            }
        }
    }

    /// Tells the server that the socket ends, and closes it.
    pub async fn close(mut self) -> Result<(), Error> {
        match self.stream.close(None).await {
            Ok(()) | Err(tungstenite::Error::ConnectionClosed) => Ok(()),
            Err(error) => Err(failure(&error)),
        }
    }

    async fn allow_control(&mut self) -> Result<(), Error> {
        let permit = self
            .proxy
            .extend(&self.scope, CONTROL_BYTES)
            .map_err(Fault::from)?;
        if let Some(renewer) = &self.renewer {
            renewer.renew(&permit).await?;
        }
        self.renewed = Instant::now();
        Ok(())
    }
}

fn refused(detail: impl Into<String>) -> Fault {
    Fault::new(FaultKind::Request, detail)
}

/// Checks the server's side of the handshake.
fn accepted(response: &Response, key: &str, protocols: bool) -> Result<(), Fault> {
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        return Err(refused(format!(
            "the server answered {} instead of opening a socket",
            response.status()
        )));
    }
    let headers = response.headers();
    let says = |name, expected: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case(expected))
    };
    let proven = headers
        .get(SEC_WEBSOCKET_ACCEPT)
        .is_some_and(|proof| proof.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes());
    if !says(UPGRADE, "websocket") || !proven {
        return Err(refused("the server does not speak WebSocket"));
    }
    if headers.contains_key(SEC_WEBSOCKET_EXTENSIONS)
        || (!protocols && headers.contains_key(SEC_WEBSOCKET_PROTOCOL))
    {
        return Err(refused("the server chose something that was not offered"));
    }
    Ok(())
}

fn failure(error: &tungstenite::Error) -> Error {
    if let tungstenite::Error::Io(cause) = error {
        if let Some(inner) = cause.get_ref() {
            if let Some(fault) = inner.downcast_ref::<Fault>() {
                return fault.clone().into();
            }
        }
        return Fault::new(FaultKind::Body, cause.to_string()).into();
    }
    Fault::new(FaultKind::Body, error.to_string()).into()
}
