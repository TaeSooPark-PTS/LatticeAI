use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{IntoUrl, Method, Response, Url};
use serde::Serialize;

use crate::http_client::HttpPurpose;
use crate::policy::{self, EgressDenied, Outgoing};

pub const NETWORK_MODE_ENV: &str = "LATTICEAI_NETWORK_MODE";

/// Whether the operator turned every outside connection off.
pub fn offline() -> bool {
    std::env::var(NETWORK_MODE_ENV).is_ok_and(|mode| mode.trim().eq_ignore_ascii_case("offline"))
}

/// An HTTP client that judges every request before it opens a connection.
#[derive(Debug, Clone)]
pub struct Client {
    inner: reqwest::Client,
    purpose: HttpPurpose,
    configured: Arc<[String]>,
    local_only: bool,
}

impl Client {
    pub(crate) fn new(inner: reqwest::Client, purpose: HttpPurpose, local_only: bool) -> Self {
        Self {
            inner,
            purpose,
            configured: Arc::default(),
            local_only,
        }
    }

    /// The same client, also allowed to reach the origin of a configured URL.
    ///
    /// The rule of the purpose still decides whether configured origins count.
    pub fn for_origin(mut self, url: &str) -> Self {
        if let Ok(parsed) = Url::parse(url) {
            let origin = policy::origin(&parsed);
            if !self.configured.contains(&origin) {
                self.configured = self.configured.iter().cloned().chain([origin]).collect();
            }
        }
        self
    }

    /// The same client, for content that must stay on this machine.
    pub fn local_only(&self) -> Self {
        Self {
            local_only: true,
            ..self.clone()
        }
    }

    pub fn purpose(&self) -> HttpPurpose {
        self.purpose
    }

    pub fn request(&self, method: Method, url: impl IntoUrl) -> RequestBuilder {
        RequestBuilder {
            inner: Ok(self.inner.request(method, url)),
            client: self.clone(),
        }
    }

    pub fn get(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::GET, url)
    }

    pub fn post(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::POST, url)
    }

    pub fn put(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::PUT, url)
    }

    pub fn patch(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::PATCH, url)
    }

    pub fn delete(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::DELETE, url)
    }

    async fn execute(&self, request: reqwest::Request) -> Result<Response, Error> {
        let body_bytes = match request.body() {
            None => Some(0),
            Some(body) => body.as_bytes().map(|bytes| bytes.len() as u64),
        };
        policy::check(
            Outgoing {
                purpose: self.purpose,
                method: request.method(),
                url: request.url(),
                body_bytes,
            },
            &self.configured,
            self.local_only,
        )?;
        Ok(self.inner.execute(request).await?)
    }
}

/// A request that has not been judged yet; [`RequestBuilder::send`] judges it.
#[derive(Debug)]
#[must_use]
pub struct RequestBuilder {
    inner: Result<reqwest::RequestBuilder, Error>,
    client: Client,
}

impl RequestBuilder {
    fn map(self, change: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder) -> Self {
        Self {
            inner: self.inner.map(change),
            client: self.client,
        }
    }

    pub fn header(self, name: impl TryInto<HeaderName>, value: impl TryInto<HeaderValue>) -> Self {
        let (Ok(name), Ok(value)) = (name.try_into(), value.try_into()) else {
            return Self {
                inner: self.inner.and(Err(Error::Header)),
                client: self.client,
            };
        };
        self.map(|inner| inner.header(name, value))
    }

    pub fn headers(self, headers: HeaderMap) -> Self {
        self.map(|inner| inner.headers(headers))
    }

    pub fn bearer_auth(self, token: impl fmt::Display) -> Self {
        self.map(|inner| inner.bearer_auth(token))
    }

    pub fn query<T: Serialize + ?Sized>(self, query: &T) -> Self {
        self.map(|inner| inner.query(query))
    }

    pub fn json<T: Serialize + ?Sized>(self, value: &T) -> Self {
        self.map(|inner| inner.json(value))
    }

    pub fn body(self, body: impl Into<reqwest::Body>) -> Self {
        self.map(|inner| inner.body(body))
    }

    pub fn timeout(self, limit: Duration) -> Self {
        self.map(|inner| inner.timeout(limit))
    }

    pub async fn send(self) -> Result<Response, Error> {
        let request = self.inner?.build()?;
        self.client.execute(request).await
    }
}

#[derive(Debug)]
pub enum Error {
    Denied(EgressDenied),
    /// A header name or value held characters that HTTP does not allow.
    Header,
    Transport(reqwest::Error),
}

impl Error {
    pub fn denied(&self) -> Option<&EgressDenied> {
        match self {
            Self::Denied(denied) => Some(denied),
            Self::Header | Self::Transport(_) => None,
        }
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Transport(error) if error.is_timeout())
    }

    pub fn is_connect(&self) -> bool {
        matches!(self, Self::Transport(error) if error.is_connect())
    }

    pub fn is_request(&self) -> bool {
        matches!(self, Self::Transport(error) if error.is_request())
    }

    pub fn is_builder(&self) -> bool {
        match self {
            Self::Denied(_) => false,
            Self::Header => true,
            Self::Transport(error) => error.is_builder(),
        }
    }

    pub fn is_body(&self) -> bool {
        matches!(self, Self::Transport(error) if error.is_body())
    }

    pub fn is_decode(&self) -> bool {
        matches!(self, Self::Transport(error) if error.is_decode())
    }

    /// The same error without the address, which may hold a secret.
    pub fn without_url(self) -> Self {
        match self {
            Self::Transport(error) => Self::Transport(error.without_url()),
            other => other,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Denied(denied) => denied.fmt(formatter),
            Self::Header => formatter.write_str("the request has an invalid header"),
            Self::Transport(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Denied(_) | Self::Header => None,
            Self::Transport(error) => std::error::Error::source(error),
        }
    }
}

impl From<EgressDenied> for Error {
    fn from(denied: EgressDenied) -> Self {
        Self::Denied(denied)
    }
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Transport(error)
    }
}

#[cfg(test)]
mod tests;
