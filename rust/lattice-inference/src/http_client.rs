use std::error::Error;
use std::fmt;
use std::time::Duration;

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

    pub const fn purpose(&self) -> HttpPurpose {
        self.purpose
    }

    pub const fn redirects(&self) -> Redirects {
        self.redirects
    }

    pub const fn proxy(&self) -> ProxyRoute {
        self.proxy
    }

    pub fn build(self) -> Result<reqwest::Client, HttpClientError> {
        let mut builder = reqwest::ClientBuilder::new();
        if self.proxy == ProxyRoute::Bypass {
            builder = builder.no_proxy();
        }
        if self.redirects == Redirects::Refuse {
            builder = builder.redirect(reqwest::redirect::Policy::none());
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
