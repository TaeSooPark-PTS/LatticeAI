use std::error::Error;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::client::{offline, Client};
use crate::policy::{self, Reach};
use crate::stream::StreamProtocol;

pub(crate) const MAX_REDIRECTS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HttpPurpose {
    ModelProvider,
    LocalWorker,
    LocalService,
    LocalBridge,
    McpServer,
    WebFetch,
    ModelDownload,
    /// A program that this one started and that connects by itself.
    ChildProgram,
    /// A pack of the plugin system, to an address that its owner agreed to.
    Pack,
    /// Another device of the same owner, over QUIC on the local network.
    PairedDevice,
    /// A stream of a pack that is not HTTP: mail, a broker or plain TLS.
    PackStream,
    /// A relay that passes sealed frames between two paired devices.
    DeviceRelay,
    /// The collector that an organization's signed policy names for audit events.
    AuditCollector,
}

impl HttpPurpose {
    pub const ALL: [Self; 13] = [
        Self::ModelProvider,
        Self::LocalWorker,
        Self::LocalService,
        Self::LocalBridge,
        Self::McpServer,
        Self::WebFetch,
        Self::ModelDownload,
        Self::ChildProgram,
        Self::Pack,
        Self::PackStream,
        Self::PairedDevice,
        Self::DeviceRelay,
        Self::AuditCollector,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ModelProvider => "model provider",
            Self::LocalWorker => "local worker",
            Self::LocalService => "local service",
            Self::LocalBridge => "local bridge",
            Self::McpServer => "MCP server",
            Self::WebFetch => "web fetch",
            Self::ModelDownload => "model download",
            Self::ChildProgram => "child program",
            Self::Pack => "pack",
            Self::PackStream => "pack stream",
            Self::PairedDevice => "paired device",
            Self::DeviceRelay => "device relay",
            Self::AuditCollector => "audit collector",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Redirects {
    Follow,
    Refuse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProxyRoute {
    System,
    Bypass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpClientSpec {
    purpose: HttpPurpose,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
    read_timeout: Option<Duration>,
    redirects: Redirects,
    proxy: ProxyRoute,
    user_agent: Option<&'static str>,
    local_only: bool,
}

impl HttpClientSpec {
    pub const fn new(purpose: HttpPurpose) -> Self {
        Self {
            purpose,
            timeout: None,
            connect_timeout: None,
            read_timeout: None,
            redirects: Redirects::Follow,
            proxy: ProxyRoute::System,
            user_agent: None,
            local_only: false,
        }
    }

    pub const fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }

    pub const fn connect_timeout(mut self, limit: Duration) -> Self {
        self.connect_timeout = Some(limit);
        self
    }

    pub const fn read_timeout(mut self, limit: Duration) -> Self {
        self.read_timeout = Some(limit);
        self
    }

    pub const fn refuse_redirects(mut self) -> Self {
        self.redirects = Redirects::Refuse;
        self
    }

    pub const fn bypass_proxy(mut self) -> Self {
        self.proxy = ProxyRoute::Bypass;
        self
    }

    pub const fn user_agent(mut self, agent: &'static str) -> Self {
        self.user_agent = Some(agent);
        self
    }

    /// Refuses every host other than this machine, whatever the purpose allows.
    pub const fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }

    pub const fn purpose(&self) -> HttpPurpose {
        self.purpose
    }

    pub const fn redirects(&self) -> Redirects {
        self.redirects
    }

    pub const fn proxy(&self) -> ProxyRoute {
        self.proxy
    }

    /// Builds the client. `LATTICEAI_NETWORK_MODE=offline` makes it local only.
    pub fn build(self) -> Result<Client, HttpClientError> {
        let shape = self.sealed();
        let here = Shape {
            proxy: ProxyRoute::Bypass,
            local_only: true,
            ..shape.clone()
        };
        Ok(Client::new(here.open()?, shape))
    }

    /// The shape of this client, local only when the operator went offline.
    pub(crate) fn sealed(self) -> Shape {
        Shape {
            purpose: self.purpose,
            timeout: self.timeout,
            connect_timeout: self.connect_timeout,
            read_timeout: self.read_timeout,
            redirects: self.redirects,
            proxy: self.proxy,
            user_agent: self.user_agent.map(str::to_owned),
            local_only: self.local_only || offline(),
            upgrades: false,
            speaks: None,
            fixed_origin: false,
        }
    }
}

/// How a client connects. Requests with an equal shape share their connections.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Shape {
    pub(crate) purpose: HttpPurpose,
    pub(crate) timeout: Option<Duration>,
    pub(crate) connect_timeout: Option<Duration>,
    pub(crate) read_timeout: Option<Duration>,
    pub(crate) redirects: Redirects,
    pub(crate) proxy: ProxyRoute,
    pub(crate) user_agent: Option<String>,
    pub(crate) local_only: bool,
    /// Whether a connection may turn into a two-way stream, which needs HTTP/1.1.
    pub(crate) upgrades: bool,
    /// What is spoken on a stream that is not HTTP.
    pub(crate) speaks: Option<StreamProtocol>,
    /// Whether redirects must stay on the origin that a permit names.
    pub(crate) fixed_origin: bool,
}

impl Shape {
    fn redirect_policy(&self) -> reqwest::redirect::Policy {
        if self.redirects == Redirects::Refuse {
            return reqwest::redirect::Policy::none();
        }
        let (purpose, local_only) = (self.purpose, self.local_only);
        let fixed_origin = self.fixed_origin;
        reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            let allowed = attempt.previous().last().is_some_and(|from| {
                may_follow(purpose, from, attempt.url(), local_only)
                    && (!fixed_origin || policy::origin(from) == policy::origin(attempt.url()))
            });
            if allowed {
                attempt.follow()
            } else {
                attempt.error("the redirect leaves the hosts approved for this purpose")
            }
        })
    }

    pub(crate) fn open(&self) -> Result<reqwest::Client, HttpClientError> {
        let mut builder = reqwest::ClientBuilder::new().redirect(self.redirect_policy());
        if self.proxy == ProxyRoute::Bypass {
            builder = builder.no_proxy();
        }
        if self.upgrades {
            builder = builder.http1_only();
        }
        if let Some(agent) = &self.user_agent {
            builder = builder.user_agent(agent);
        }
        if let Some(limit) = self.timeout {
            builder = builder.timeout(limit);
        }
        if let Some(limit) = self.connect_timeout {
            builder = builder.connect_timeout(limit);
        }
        if let Some(limit) = self.read_timeout {
            builder = builder.read_timeout(limit);
        }
        builder.build().map_err(|error| HttpClientError {
            purpose: self.purpose,
            detail: error.to_string(),
        })
    }
}

/// Whether a redirect may be followed. A host may not point at one that is
/// closer to this machine than itself.
pub(crate) fn may_follow(
    purpose: HttpPurpose,
    from: &reqwest::Url,
    to: &reqwest::Url,
    local_only: bool,
) -> bool {
    policy::may_follow(purpose, from, to, local_only) && Reach::of_url(to) >= Reach::of_url(from)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpClientError {
    purpose: HttpPurpose,
    detail: String,
}

impl HttpClientError {
    pub const fn purpose(&self) -> HttpPurpose {
        self.purpose
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for HttpClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "failed to build {} HTTP client: {}",
            self.purpose.label(),
            self.detail
        )
    }
}

impl Error for HttpClientError {}

#[cfg(test)]
mod tests;
