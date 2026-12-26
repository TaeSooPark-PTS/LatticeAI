//! One request with everything that decides how it is sent.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use lattice_base::runtime::lock;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Request, Url};
use tokio::net::TcpStream;

use crate::fault::{Fault, FaultKind};
use crate::http_client::{HttpClientSpec, Shape};
use crate::permit::{EgressScope, PermitRefusal};

const KEPT_CLIENTS: usize = 64;

/// A request that is ready to be charged to a permit and sent.
#[derive(Debug)]
pub struct Call {
    pub(crate) shape: Shape,
    pub(crate) request: Request,
    pub(crate) credential: Option<String>,
}

impl Call {
    pub fn new(spec: HttpClientSpec, method: Method, url: Url) -> Self {
        Self {
            shape: Shape {
                fixed_origin: true,
                ..spec.sealed()
            },
            request: Request::new(method, url),
            credential: None,
        }
    }

    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.request.headers_mut().append(name, value);
        self
    }

    pub fn body(mut self, body: impl Into<reqwest::Body>) -> Self {
        *self.request.body_mut() = Some(body.into());
        self
    }

    pub fn timeout(mut self, limit: Duration) -> Self {
        *self.request.timeout_mut() = Some(limit);
        self
    }

    /// Names the credential that is added at the last step.
    pub fn credential(mut self, name: &str) -> Self {
        self.credential = Some(name.to_owned());
        self
    }

    /// Asks for a two-way stream instead of a response body.
    pub(crate) fn upgrading(mut self) -> Self {
        self.shape.upgrades = true;
        self
    }

    /// The scope that a permit for this request must have.
    pub fn scope(&self) -> Result<EgressScope, PermitRefusal> {
        EgressScope::of(self.shape.purpose, self.request.url()).ok_or(PermitRefusal::Scope)
    }

    /// The size of the body, or nothing for a stream of unknown length.
    pub fn body_bytes(&self) -> Option<u64> {
        self.request
            .body()
            .map_or(Some(0), |body| body.as_bytes().map(|b| b.len() as u64))
    }

    /// The size of the method, the address and the headers.
    pub fn head_bytes(&self) -> u64 {
        head_bytes(
            self.request.method(),
            self.request.url(),
            self.request.headers(),
        )
    }
}

pub(crate) fn head_bytes(method: &Method, url: &Url, headers: &HeaderMap) -> u64 {
    let fields: usize = headers
        .iter()
        .map(|(name, value)| name.as_str().len() + value.len())
        .sum();
    (method.as_str().len() + url.as_str().len() + fields) as u64
}

/// Connects to the host of a URL without speaking HTTP to it.
pub(crate) async fn connect(url: &Url, limit: Duration) -> Result<TcpStream, Fault> {
    let failed = |detail: String| Fault::new(FaultKind::Connect, detail);
    let host = url
        .host_str()
        .ok_or_else(|| failed("no host".into()))?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .ok_or_else(|| failed("no port".into()))?;
    let stream = tokio::time::timeout(limit, TcpStream::connect((host, port)))
        .await
        .map_err(|_| Fault::new(FaultKind::Timeout, "the server did not answer"))?
        .map_err(|error| failed(error.to_string()))?;
    stream
        .set_nodelay(true)
        .map_err(|error| failed(error.to_string()))?;
    Ok(stream)
}

/// The open connections, shared by requests that connect in the same way.
#[derive(Debug, Default)]
pub(crate) struct Dialer {
    clients: Mutex<HashMap<Shape, reqwest::Client>>,
}

impl Dialer {
    pub(crate) fn client(&self, shape: &Shape) -> Result<reqwest::Client, Fault> {
        let mut clients = lock(&self.clients);
        if let Some(client) = clients.get(shape) {
            return Ok(client.clone());
        }
        let client = shape
            .open()
            .map_err(|error| Fault::new(FaultKind::Request, error.to_string()))?;
        if clients.len() >= KEPT_CLIENTS {
            clients.clear();
        }
        clients.insert(shape.clone(), client.clone());
        Ok(client)
    }

    /// Closes the connections that wait for another request.
    pub(crate) fn forget(&self) {
        lock(&self.clients).clear();
    }
}
