//! The client of the host on this machine.
//!
//! The installation is named by `x-lattice-token` and the person by the session cookie. The host
//! reads a bearer token as a person, before the cookie, so the installation must never use one.

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use lattice_auth::cookies::SESSION_COOKIE_NAME;
use lattice_auth::install_token::LOCAL_TOKEN_HEADER;
use lattice_egress::header::{HeaderMap, HeaderName, HeaderValue, COOKIE, ORIGIN, SET_COOKIE};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::{Client, Method, RequestBuilder, StatusCode, Url};
use serde_json::Value;

use crate::discovery::Host;

const CLIENT_HEADER: &str = "x-lattice-client";
const CLIENT_NAME: &str = "desktop";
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
    Refused {
        status: u16,
        detail: String,
    },
    /// The request or its answer does not have the expected form.
    Malformed,
}

impl fmt::Display for GatewayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => formatter.write_str("no host answers on this machine"),
            Self::NotPaired => formatter.write_str("the host refused the local token"),
            Self::SignInRequired => formatter.write_str("the host asks for a sign-in"),
            Self::NeedsSecurityKey { path } => write!(formatter, "{path} needs a security key"),
            Self::Refused { status, detail } => write!(formatter, "{status}: {detail}"),
            Self::Malformed => formatter.write_str("the exchange with the host was malformed"),
        }
    }
}

impl std::error::Error for GatewayError {}

/// A connection to one host, with the sign-in of one person.
pub struct Gateway {
    http: Client,
    host: Host,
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
            session: Mutex::new(None),
        })
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    pub fn signed_in(&self) -> bool {
        self.session().is_some()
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

    /// Sends one request and reads its whole answer.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, GatewayError> {
        let mut request = self.request(method, path)?.timeout(ANSWER);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|error| {
            if error.is_connect() || error.is_timeout() {
                GatewayError::Unreachable
            } else {
                GatewayError::Malformed
            }
        })?;
        self.keep_session(response.headers());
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
        _ => GatewayError::Refused {
            status: status.as_u16(),
            detail: body["detail"].as_str().unwrap_or_default().to_owned(),
        },
    }
}

#[cfg(test)]
mod tests;
