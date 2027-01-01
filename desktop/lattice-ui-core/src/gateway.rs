//! The client of the host on this machine.
//!
//! The installation is named by `x-lattice-token` and the person by the session cookie. The host
//! reads a bearer token as a person, before the cookie, so the installation must never use one.

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use lattice_auth::cookies::SESSION_COOKIE_NAME;
use lattice_auth::install_token::LOCAL_TOKEN_HEADER;
use lattice_egress::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, CONNECTION, CONTENT_TYPE, COOKIE, ORIGIN,
    SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, SET_COOKIE, UPGRADE,
};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::{Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role as WebSocketRole;
use tokio_tungstenite::WebSocketStream;

use crate::discovery::Host;
use crate::i18n::Language;
use crate::sse::{Frame, Reader};

const CLIENT_HEADER: &str = "x-lattice-client";
const CLIENT_NAME: &str = "desktop";
const LANGUAGE_HEADER: &str = "x-lattice-language";
const EVENTS: &str = "text/event-stream";
const CONNECT: Duration = Duration::from_secs(3);
const ANSWER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayError {
    /// No host answers at the address.
    Unreachable,
    /// The host does not accept the token of this installation.
    NotPaired,
    SignInRequired,
    /// Only a browser at `localhost` can sign this action with a security key.
    NeedsSecurityKey {
        path: String,
    },
    Refused(Box<Refusal>),
    /// The stream ended before its last frame.
    Interrupted,
    /// The request or its answer does not have the expected form.
    Malformed,
}

/// Why the host said no.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    /// The name of the reason, which tells apart what the same status can mean.
    pub code: Option<String>,
    /// The reason in the language of the person.
    pub detail: String,
    /// Everything that the host answered, with the numbers that a code may come with.
    pub body: Value,
}

impl Refusal {
    fn read(status: StatusCode, body: Value) -> Self {
        let inner = &body["detail"];
        Self {
            status: status.as_u16(),
            code: first_text([
                &body["code"],
                &inner["code"],
                &body["error"],
                &inner["error"],
            ])
            .map(Into::into),
            detail: first_text([inner, &inner["detail"], &inner["message"], &body["message"]])
                .unwrap_or_default()
                .to_owned(),
            body,
        }
    }
}

fn first_text<const N: usize>(places: [&Value; N]) -> Option<&str> {
    places.into_iter().find_map(Value::as_str)
}

impl fmt::Display for GatewayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => formatter.write_str("no host answers on this machine"),
            Self::NotPaired => formatter.write_str("the host refused the local token"),
            Self::SignInRequired => formatter.write_str("the host asks for a sign-in"),
            Self::NeedsSecurityKey { path } => write!(formatter, "{path} needs a security key"),
            Self::Refused(refusal) => {
                let Refusal {
                    status,
                    code,
                    detail,
                    ..
                } = &**refusal;
                let code = code.as_deref().unwrap_or("no code");
                write!(formatter, "{status} ({code}): {detail}")
            }
            Self::Interrupted => formatter.write_str("the answer of the host broke off"),
            Self::Malformed => formatter.write_str("the exchange with the host was malformed"),
        }
    }
}

impl std::error::Error for GatewayError {}

/// A connection to one host, with the sign-in of one person.
pub struct Gateway {
    http: Client,
    host: Host,
    language: Mutex<Language>,
    session: Mutex<Option<HeaderValue>>,
}

impl fmt::Debug for Gateway {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Gateway")
            .field("host", &self.host)
            .field("signed_in", &self.signed_in())
            .finish_non_exhaustive()
    }
}

impl Gateway {
    pub fn new(host: Host) -> Result<Self, GatewayError> {
        let http = HttpClientSpec::new(HttpPurpose::LocalService)
            .local_only()
            .bypass_proxy()
            .refuse_redirects()
            .connect_timeout(CONNECT)
            .build()
            .map_err(|_| GatewayError::Malformed)?;
        Ok(Self {
            http,
            host,
            language: Mutex::default(),
            session: Mutex::new(None),
        })
    }

    /// Names the language of what the host says from now on.
    pub fn speak(&self, language: Language) {
        *self.language.lock().unwrap_or_else(PoisonError::into_inner) = language;
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    pub fn signed_in(&self) -> bool {
        self.session().is_some()
    }

    fn language(&self) -> Language {
        *self.language.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn session(&self) -> MutexGuard<'_, Option<HeaderValue>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The address of a path on this host, and never one on another.
    fn address(&self, path: &str) -> Result<Url, GatewayError> {
        let url = self
            .host
            .origin
            .join(path)
            .map_err(|_| GatewayError::Malformed)?;
        if path.starts_with('/') && url.origin() == self.host.origin.origin() {
            Ok(url)
        } else {
            Err(GatewayError::Malformed)
        }
    }

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, GatewayError> {
        let mut request = self
            .http
            .request(method, self.address(path)?)
            .header(CLIENT_HEADER, CLIENT_NAME)
            .header(LANGUAGE_HEADER, self.language().code())
            .header(ORIGIN, self.host.origin.origin().ascii_serialization());
        if let Some(token) = &self.host.token {
            let header = HeaderName::from_static(LOCAL_TOKEN_HEADER);
            request = request.secret(header, "", token.expose());
        }
        if let Some(session) = self.session().clone() {
            request = request.header(COOKIE, session);
        }
        Ok(request)
    }

    /// Sends one request and reads its whole answer, which has to be there soon.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, GatewayError> {
        let request = self.request(method, path)?.timeout(ANSWER);
        self.whole(request, path, body).await
    }

    /// Like [`Gateway::send`], for work that takes as long as it takes.
    pub async fn work(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, GatewayError> {
        self.whole(self.request(method, path)?, path, body).await
    }

    /// Asks for an answer that arrives in pieces. It has no time limit: dropping it ends it.
    pub async fn open(&self, path: &str, body: &Value) -> Result<Answer, GatewayError> {
        let request = self.request(Method::POST, path)?.json(body);
        self.stream(request, path).await
    }

    /// Listens to what the host tells by itself, without a time limit either.
    pub async fn watch(&self, path: &str) -> Result<Answer, GatewayError> {
        self.stream(self.request(Method::GET, path)?, path).await
    }

    async fn stream(&self, request: RequestBuilder, path: &str) -> Result<Answer, GatewayError> {
        let response = self.reach(request.header(ACCEPT, EVENTS)).await?;
        let status = response.status();
        if !status.is_success() {
            let bytes = response.bytes().await.unwrap_or_default();
            return Err(refusal(status, path, &bytes));
        }
        let kind = response.headers().get(CONTENT_TYPE);
        let streams = kind
            .and_then(|kind| kind.to_str().ok())
            .is_some_and(|kind| kind.starts_with(EVENTS));
        if !streams {
            return Err(GatewayError::Malformed);
        }
        Ok(Answer {
            response,
            reader: Reader::default(),
        })
    }

    /// Opens a WebSocket. The request that opens it is an ordinary one, with the same sign-in.
    pub async fn connect(&self, path: &str) -> Result<Socket, GatewayError> {
        let key = generate_key();
        let request = self
            .request(Method::GET, path)?
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_VERSION, "13")
            .header(SEC_WEBSOCKET_KEY, key.as_str());
        let response = self.reach(request).await?;
        let status = response.status();
        if status != StatusCode::SWITCHING_PROTOCOLS {
            let bytes = response.bytes().await.unwrap_or_default();
            return Err(refusal(status, path, &bytes));
        }
        let accepted = response.headers().get(SEC_WEBSOCKET_ACCEPT);
        if accepted.is_none_or(|accepted| *accepted != derive_accept_key(key.as_bytes())) {
            return Err(GatewayError::Malformed);
        }
        let stream = response.upgrade().await;
        let stream: Box<dyn Duplex> = Box::new(stream.map_err(|_| GatewayError::Malformed)?);
        Ok(WebSocketStream::from_raw_socket(stream, WebSocketRole::Client, None).await)
    }

    async fn reach(&self, request: RequestBuilder) -> Result<Response, GatewayError> {
        let response = request.send().await.map_err(|error| {
            if error.is_connect() || error.is_timeout() {
                GatewayError::Unreachable
            } else {
                GatewayError::Malformed
            }
        })?;
        self.keep_session(response.headers());
        Ok(response)
    }

    async fn whole(
        &self,
        mut request: RequestBuilder,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, GatewayError> {
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = self.reach(request).await?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|_| GatewayError::Unreachable)?;
        if status.is_success() {
            if bytes.is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_slice(&bytes).map_err(|_| GatewayError::Malformed);
        }
        Err(refusal(status, path, &bytes))
    }

    fn keep_session(&self, headers: &HeaderMap) {
        for cookie in headers.get_all(SET_COOKIE) {
            let Some(found) = cookie.to_str().ok().and_then(session_of) else {
                continue;
            };
            *self.session() = found;
        }
    }
}

/// A two-way connection to the host.
pub type Socket = WebSocketStream<Box<dyn Duplex>>;

/// The bytes of a connection in both directions.
pub trait Duplex: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Duplex for T {}

/// An answer of the host that is still arriving.
pub struct Answer {
    response: Response,
    reader: Reader,
}

impl Answer {
    /// The frames that came next, or nothing once the host closed the stream.
    pub async fn next(&mut self) -> Result<Option<Vec<Frame>>, GatewayError> {
        loop {
            let chunk = self.response.chunk().await;
            let Some(chunk) = chunk.map_err(|_| GatewayError::Interrupted)? else {
                return Ok(None);
            };
            let frames = self
                .reader
                .push(&chunk)
                .map_err(|_| GatewayError::Malformed)?;
            if !frames.is_empty() {
                return Ok(Some(frames));
            }
        }
    }
}

/// Reads a `Set-Cookie`. The outer option tells whether it is about the session at all.
#[expect(
    clippy::option_option,
    reason = "a cookie that ends the session is not a missing cookie"
)]
fn session_of(cookie: &str) -> Option<Option<HeaderValue>> {
    let mut parts = cookie.split(';').map(str::trim);
    let (name, value) = parts.next()?.split_once('=')?;
    if name != SESSION_COOKIE_NAME {
        return None;
    }
    let over = parts.any(|part| part.eq_ignore_ascii_case("max-age=0"));
    if over || value.trim_matches('"').is_empty() {
        return Some(None);
    }
    let mut kept = HeaderValue::from_str(&format!("{name}={value}")).ok()?;
    kept.set_sensitive(true);
    Some(Some(kept))
}

fn refusal(status: StatusCode, path: &str, body: &[u8]) -> GatewayError {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    match (status, body["error"].as_str()) {
        (StatusCode::PRECONDITION_REQUIRED, Some("signature_required")) => {
            GatewayError::NeedsSecurityKey {
                path: path.to_owned(),
            }
        }
        (StatusCode::UNAUTHORIZED, Some("local_token_required")) => GatewayError::NotPaired,
        (StatusCode::UNAUTHORIZED, _) => GatewayError::SignInRequired,
        _ => GatewayError::Refused(Box::new(Refusal::read(status, body))),
    }
}

#[cfg(test)]
mod tests;
