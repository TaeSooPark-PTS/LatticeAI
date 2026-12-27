use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use lattice_base::runtime::sovereign::{self, NETWORK_MODE_ENV};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION};
use reqwest::{IntoUrl, Method, Response, Url};
use serde::Serialize;

use crate::credentials::{Credential, CredentialError};
use crate::fault::{Fault, FaultKind};
use crate::http_client::{HttpPurpose, Shape};
use crate::permit::EgressPermit;
use crate::policy::{self, EgressDenied, Outgoing, Reach};
use crate::proxy::{
    self, carried_here, Carried, EgressSocket, EgressTunnel, EgressWire, OutboundProxy, Passage,
};
use crate::stream::StreamProtocol;

/// Whether the operator turned every outside connection off.
pub fn offline() -> bool {
    sovereign::is_on()
        || std::env::var(NETWORK_MODE_ENV)
            .is_ok_and(|mode| mode.trim().eq_ignore_ascii_case("offline"))
}

/// Tracks one request across policy checks, transport handoff and cancellation.
#[derive(Debug, Clone, Default)]
pub struct DispatchStatus(Arc<AtomicBool>);

impl DispatchStatus {
    pub fn started(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn mark_started(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(crate) async fn track(
        status: Option<&Self>,
        send: impl std::future::Future<Output = Result<Response, Error>>,
    ) -> Result<Response, Error> {
        let Some(status) = status else {
            return send.await;
        };
        status.mark_started();
        let response = send.await;
        if let Err(err) = &response {
            let refused = match err {
                Error::Fault(fault) => matches!(
                    fault.kind(),
                    FaultKind::Credential | FaultKind::Program | FaultKind::Permit(_)
                ),
                Error::Denied(_) | Error::Header => true,
                Error::Transport(_) => false,
            };
            if refused || err.is_connect() || err.is_builder() {
                status.0.store(false, Ordering::Release);
            }
        }
        response
    }
}

/// An HTTP client that judges every request before it opens a connection.
#[derive(Debug, Clone)]
pub struct Client {
    /// Connects to this machine only.
    here: reqwest::Client,
    rules: Arc<Rules>,
    proxy: Option<Arc<OutboundProxy>>,
}

#[derive(Debug, Clone)]
struct Rules {
    shape: Shape,
    configured: Vec<String>,
}

impl Client {
    pub(crate) fn new(here: reqwest::Client, shape: Shape) -> Self {
        Self {
            here,
            rules: Arc::new(Rules {
                shape,
                configured: Vec::new(),
            }),
            proxy: None,
        }
    }

    /// The same client, on this proxy instead of the installed one.
    pub fn through(mut self, proxy: Arc<OutboundProxy>) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// The same client, also allowed to reach the origin of a configured URL.
    ///
    /// The rule of the purpose still decides whether configured origins count.
    pub fn for_origin(mut self, url: &str) -> Self {
        if let Ok(parsed) = Url::parse(url) {
            let origin = policy::origin(&parsed);
            if !self.rules.configured.contains(&origin) {
                Arc::make_mut(&mut self.rules).configured.push(origin);
            }
        }
        self
    }

    /// The same client, for content that must stay on this machine.
    pub fn local_only(&self) -> Self {
        let mut client = self.clone();
        Arc::make_mut(&mut client.rules).shape.local_only = true;
        client
    }

    pub fn purpose(&self) -> HttpPurpose {
        self.rules.shape.purpose
    }

    pub fn request(&self, method: Method, url: impl IntoUrl) -> RequestBuilder {
        RequestBuilder {
            inner: Ok(self.here.request(method, url)),
            client: self.clone(),
            extras: Box::default(),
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

    /// Opens a stream to the host of `url` for a program that speaks for itself.
    pub(crate) async fn open_tunnel(
        &self,
        url: Url,
        carried: Carried,
    ) -> Result<EgressTunnel, Error> {
        let request = reqwest::Request::new(Method::CONNECT, url);
        let extras = Box::new(Extras {
            carried,
            ..Extras::default()
        });
        if let Err(denied) = self.judge(&request) {
            return Err(self.turned_away(request, extras, denied).await);
        }
        let proxy = self.proxy()?;
        Box::pin(proxy.open_tunnel(self.passage(request, *extras))).await
    }

    /// Opens a stream that is not HTTP and signs in with this name and password.
    ///
    /// They go to the vault of the proxy, and the process that owns the connection uses them.
    pub async fn open_wire(
        &self,
        url: Url,
        protocol: StreamProtocol,
        sign_in: Option<(&str, &str)>,
        carried: Carried,
    ) -> Result<EgressWire, Error> {
        let mut client = self.clone();
        Arc::make_mut(&mut client.rules).shape.speaks = Some(protocol);
        let request = reqwest::Request::new(Method::CONNECT, url);
        let mut extras = Box::new(Extras {
            carried,
            ..Extras::default()
        });
        if let Err(denied) = client.judge(&request) {
            return Err(client.turned_away(request, extras, denied).await);
        }
        let proxy = client.proxy()?;
        if let Some((user, password)) = sign_in {
            let origin = policy::origin(request.url());
            let name = lattice_base::runtime::sha256_hex(&[&origin, user, password]);
            let credential = Credential::sign_in(&name, request.url().as_str(), user, password)
                .map_err(|error| Fault::new(FaultKind::Credential, error.to_string()))?;
            extras.credential = Some(proxy.vault().keep(credential));
        }
        Box::pin(proxy.open_wire(client.passage(request, *extras), protocol)).await
    }

    fn proxy(&self) -> Result<Arc<OutboundProxy>, Error> {
        self.proxy.clone().map_or_else(proxy::current, Ok)
    }

    fn judge(&self, request: &reqwest::Request) -> Result<(), EgressDenied> {
        let body_bytes = match request.body() {
            None => Some(0),
            Some(body) => body.as_bytes().map(|bytes| bytes.len() as u64),
        };
        policy::check(
            Outgoing {
                purpose: self.rules.shape.purpose,
                method: request.method(),
                url: request.url(),
                body_bytes,
            },
            &self.rules.configured,
            self.rules.shape.local_only,
        )
    }

    async fn execute(
        &self,
        mut request: reqwest::Request,
        mut extras: Box<Extras>,
    ) -> Result<Response, Error> {
        self.settle(&mut request, &mut extras)?;
        if let Err(denied) = self.judge(&request) {
            return Err(self.turned_away(request, extras, denied).await);
        }
        if Reach::of_url(request.url()) == Reach::Loopback {
            if let Some(name) = &extras.credential {
                let url = request.url().clone();
                self.proxy()?.vault().inject(
                    name,
                    self.rules.shape.purpose,
                    &url,
                    request.headers_mut(),
                )?;
            }
            return DispatchStatus::track(extras.dispatch.as_ref(), async {
                Ok(self.here.execute(request).await?)
            })
            .await;
        }
        let proxy = self.proxy()?;
        let dispatch = extras.dispatch.take();
        proxy
            .send(self.passage(request, *extras), dispatch.as_ref())
            .await
    }

    /// Moves a secret of the caller into the vault, so that only its name travels on.
    fn settle(&self, request: &mut reqwest::Request, extras: &mut Extras) -> Result<(), Error> {
        let Some(secret) = extras.secret.take() else {
            return Ok(());
        };
        if Reach::of_url(request.url()) != Reach::Loopback {
            match secret.credential(request.url()) {
                Ok(credential) => {
                    extras.credential = Some(self.proxy()?.vault().keep(credential));
                    return Ok(());
                }
                Err(CredentialError::Header) => return Err(Error::Header),
                Err(_) => {}
            }
        }
        let mut value = HeaderValue::from_str(&format!("{}{}", secret.prefix, secret.value))
            .map_err(|_| Error::Header)?;
        value.set_sensitive(true);
        request.headers_mut().insert(secret.header, value);
        Ok(())
    }

    /// Records a request that the rule of its purpose refused.
    async fn turned_away(
        &self,
        request: reqwest::Request,
        extras: Box<Extras>,
        denied: EgressDenied,
    ) -> Error {
        let error = denied.into();
        if let Ok(proxy) = self.proxy() {
            proxy
                .turn_away(&self.passage(request, *extras), &error)
                .await;
        }
        error
    }

    fn passage(&self, request: reqwest::Request, extras: Extras) -> Passage {
        Passage {
            shape: self.rules.shape.clone(),
            request,
            credential: extras.credential,
            permit: extras.permit,
            carried: extras.carried.and(carried_here()),
        }
    }
}

/// What a request brings along that is not part of HTTP.
#[derive(Debug, Default)]
struct Extras {
    dispatch: Option<DispatchStatus>,
    secret: Option<Secret>,
    credential: Option<String>,
    permit: Option<EgressPermit>,
    carried: Carried,
}

/// A header value of the caller that must not be seen by anyone but its origin.
struct Secret {
    header: HeaderName,
    prefix: &'static str,
    value: String,
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Secret({})", self.header)
    }
}

impl Secret {
    fn credential(&self, url: &Url) -> Result<Credential, CredentialError> {
        let name = lattice_base::runtime::sha256_hex(&[
            &policy::origin(url),
            self.header.as_str(),
            self.prefix,
            &self.value,
        ]);
        let header = self.header.as_str();
        Credential::header(&name, url.as_str(), header, self.prefix, &self.value)
    }
}

/// A request that has not been judged yet; [`RequestBuilder::send`] judges it.
#[derive(Debug)]
#[must_use]
pub struct RequestBuilder {
    inner: Result<reqwest::RequestBuilder, Error>,
    client: Client,
    extras: Box<Extras>,
}

impl RequestBuilder {
    fn map(self, change: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder) -> Self {
        Self {
            inner: self.inner.map(change),
            ..self
        }
    }

    pub fn header(self, name: impl TryInto<HeaderName>, value: impl TryInto<HeaderValue>) -> Self {
        let (Ok(name), Ok(value)) = (name.try_into(), value.try_into()) else {
            return Self {
                inner: self.inner.and(Err(Error::Header)),
                ..self
            };
        };
        self.map(|inner| inner.header(name, value))
    }

    pub fn headers(self, headers: HeaderMap) -> Self {
        self.map(|inner| inner.headers(headers))
    }

    pub fn bearer_auth(self, token: impl fmt::Display) -> Self {
        self.secret(AUTHORIZATION, "Bearer ", token)
    }

    /// Sends a secret in this header, after `prefix`.
    ///
    /// It goes to the vault of the proxy and joins the request at the last step before it leaves.
    pub fn secret(
        mut self,
        header: HeaderName,
        prefix: &'static str,
        value: impl fmt::Display,
    ) -> Self {
        self.extras.secret = Some(Secret {
            header,
            prefix,
            value: value.to_string(),
        });
        self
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

    /// Names a credential of the proxy's vault, which is added at the last step.
    pub fn credential(mut self, name: &str) -> Self {
        self.extras.credential = Some(name.to_owned());
        self
    }

    /// Sends on this permit instead of one that the proxy issues.
    pub fn permit(mut self, permit: EgressPermit) -> Self {
        self.extras.permit = Some(permit);
        self
    }

    /// Declares what the request was made from.
    pub fn carrying(mut self, carried: Carried) -> Self {
        self.extras.carried = carried;
        self
    }

    pub(crate) fn track_dispatch(mut self, status: DispatchStatus) -> Self {
        self.extras.dispatch = Some(status);
        self
    }

    pub async fn send(self) -> Result<Response, Error> {
        let request = self.inner?.build()?;
        Box::pin(self.client.execute(request, self.extras)).await
    }

    /// Opens a WebSocket at this address, whose scheme is `http` or `https`.
    pub async fn open_socket(self) -> Result<EgressSocket, Error> {
        let mut request = self.inner?.build()?;
        let mut extras = self.extras;
        self.client.settle(&mut request, &mut extras)?;
        if let Err(denied) = self.client.judge(&request) {
            let error = Box::pin(self.client.turned_away(request, extras, denied)).await;
            return Err(error);
        }
        let proxy = self.client.proxy()?;
        let passage = self.client.passage(request, *extras);
        Box::pin(proxy.open_socket(passage)).await
    }
}

#[derive(Debug)]
pub enum Error {
    Denied(EgressDenied),
    /// A header name or value held characters that HTTP does not allow.
    Header,
    Transport(reqwest::Error),
    /// The permit, the credential or the daemon did not let the request pass.
    Fault(Fault),
}

impl Error {
    pub fn denied(&self) -> Option<&EgressDenied> {
        match self {
            Self::Denied(denied) => Some(denied),
            Self::Header | Self::Transport(_) | Self::Fault(_) => None,
        }
    }

    pub fn is_timeout(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_timeout(),
            Self::Fault(fault) => fault.kind() == FaultKind::Timeout,
            Self::Denied(_) | Self::Header => false,
        }
    }

    pub fn is_connect(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_connect(),
            Self::Fault(fault) => fault.kind() == FaultKind::Connect,
            Self::Denied(_) | Self::Header => false,
        }
    }

    pub fn is_request(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_request(),
            Self::Fault(fault) => fault.kind() == FaultKind::Request,
            Self::Denied(_) | Self::Header => false,
        }
    }

    pub fn is_builder(&self) -> bool {
        match self {
            Self::Denied(_) | Self::Fault(_) => false,
            Self::Header => true,
            Self::Transport(error) => error.is_builder(),
        }
    }

    pub fn is_body(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_body(),
            Self::Fault(fault) => fault.kind() == FaultKind::Body,
            Self::Denied(_) | Self::Header => false,
        }
    }

    pub fn is_decode(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_decode(),
            Self::Fault(fault) => fault.kind() == FaultKind::Decode,
            Self::Denied(_) | Self::Header => false,
        }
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
            Self::Fault(fault) => fault.fmt(formatter),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Denied(_) | Self::Header => None,
            Self::Transport(error) => std::error::Error::source(error),
            Self::Fault(fault) => Some(fault),
        }
    }
}

impl From<EgressDenied> for Error {
    fn from(denied: EgressDenied) -> Self {
        Self::Denied(denied)
    }
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Transport(error)
    }
}

#[cfg(test)]
mod tests;
