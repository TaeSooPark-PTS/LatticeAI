use std::error::Error;
use std::fmt;
use std::time::Duration;

use crate::client::{offline, Client};
use crate::policy;

const MAX_REDIRECTS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HttpPurpose {
    ModelProvider,
    LocalWorker,
    LocalService,
    LocalBridge,
    McpServer,
    WebFetch,
    ModelDownload,
}

impl HttpPurpose {
    pub const ALL: [Self; 7] = [
        Self::ModelProvider,
        Self::LocalWorker,
        Self::LocalService,
        Self::LocalBridge,
        Self::McpServer,
        Self::WebFetch,
        Self::ModelDownload,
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
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redirects {
    Follow,
    Refuse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    fn redirect_policy(self, local_only: bool) -> reqwest::redirect::Policy {
        if self.redirects == Redirects::Refuse {
            return reqwest::redirect::Policy::none();
        }
        let purpose = self.purpose;
        reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            let allowed = attempt
                .previous()
                .last()
                .is_some_and(|from| policy::may_follow(purpose, from, attempt.url(), local_only));
            if allowed {
                attempt.follow()
            } else {
                attempt.error("the redirect leaves the hosts approved for this purpose")
            }
        })
    }

    /// Builds the client. `LATTICEAI_NETWORK_MODE=offline` makes it local only.
    pub fn build(self) -> Result<Client, HttpClientError> {
        let local_only = self.local_only || offline();
        let mut builder = reqwest::ClientBuilder::new().redirect(self.redirect_policy(local_only));
        if self.proxy == ProxyRoute::Bypass {
            builder = builder.no_proxy();
        }
        if let Some(agent) = self.user_agent {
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
        builder
            .build()
            .map(|inner| Client::new(inner, self.purpose, local_only))
            .map_err(|error| HttpClientError {
                purpose: self.purpose,
                detail: error.to_string(),
            })
    }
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
