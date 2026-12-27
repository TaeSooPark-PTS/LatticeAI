mod anthropic;
mod gemini;
pub mod ollama;
mod openai;
mod stream;
#[cfg(test)]
mod wire_tests;

use std::fmt;
use std::time::Duration;

use reqwest::header::HeaderName;

use crate::{Client, RequestBuilder, Response, Url};
use serde_json::Value;

pub use stream::LlmStream;

const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    OpenAi,
    Anthropic,
    Gemini,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "openai" | "openai_compatible" | "openai-compatible" | "ollama" | "omlx"
            | "llamacpp" | "vllm" | "lmstudio" | "openrouter" | "groq" | "together" | "xai" => {
                Some(Self::OpenAi)
            }
            "anthropic" => Some(Self::Anthropic),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }

    pub fn default_base_url(name: &str) -> Option<&'static str> {
        match name.trim().to_ascii_lowercase().as_str() {
            "ollama" => Some("http://127.0.0.1:11434/v1"),
            "llamacpp" => Some("http://127.0.0.1:8080/v1"),
            "lmstudio" => Some("http://127.0.0.1:1234/v1"),
            "omlx" | "vllm" => Some("http://127.0.0.1:8000/v1"),
            "openai" => Some("https://api.openai.com/v1"),
            "openrouter" => Some("https://openrouter.ai/api/v1"),
            "groq" => Some("https://api.groq.com/openai/v1"),
            "together" => Some("https://api.together.xyz/v1"),
            "xai" => Some("https://api.x.ai/v1"),
            "anthropic" => Some("https://api.anthropic.com/v1"),
            "gemini" => Some("https://generativelanguage.googleapis.com/v1beta"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Endpoint,
    Model,
    HeadersTimeout,
    IdleTimeout,
    Connection,
    Rejected(u16),
    InvalidResponse,
    Provider,
    Limit,
    UnsupportedImage,
    /// The egress policy refused the request before a connection opened.
    Refused,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(status) => write!(f, "provider answered {status}"),
            other => f.write_str(match other {
                Self::Endpoint => "invalid provider endpoint",
                Self::Model => "invalid or missing provider model",
                Self::HeadersTimeout => "response headers timed out",
                Self::IdleTimeout => "idle stream read timed out",
                Self::Connection => "provider connection failed",
                Self::InvalidResponse => "invalid provider response",
                Self::Provider => "provider reported an error",
                Self::Limit => "provider response exceeds size limit",
                Self::UnsupportedImage => "provider does not support this image input",
                Self::Refused => "the network policy refused the provider's address",
                Self::Rejected(_) => unreachable!(),
            }),
        }
    }
}

impl std::error::Error for TransportError {}

#[derive(Debug, Clone, Copy)]
pub struct Completion<'a> {
    pub model: &'a str,
    pub system: &'a str,
    pub history: &'a [lattice_base::chat_layout::HistoryMessage],
    pub user: &'a str,
    pub max_tokens: i64,
    pub temperature: f64,
    pub image_data: Option<&'a str>,
}

#[derive(Clone)]
pub struct LlmHttp {
    client: Client,
    provider: Provider,
    endpoint: Url,
    key: String,
    headers: Duration,
    idle: Duration,
    slot: Option<(u32, bool)>,
    dispatch: Option<crate::DispatchStatus>,
}

impl LlmHttp {
    pub fn new(
        provider: Provider,
        endpoint: &str,
        key: impl Into<String>,
    ) -> Result<Self, TransportError> {
        let endpoint = parse_endpoint(endpoint)?;
        Ok(Self {
            client: provider_client()?.for_origin(endpoint.as_str()),
            provider,
            endpoint,
            key: key.into(),
            headers: crate::worker::DEFAULT_TIMEOUT,
            idle: crate::worker::DEFAULT_TIMEOUT,
            slot: None,
            dispatch: None,
        })
    }

    pub fn with_deadlines(mut self, headers: Duration, idle: Duration) -> Self {
        self.headers = headers;
        self.idle = idle;
        self
    }

    /// Names the slot of a local model server that is to answer, and whether the server may
    /// continue the prompt that the slot already holds.
    pub fn with_slot(mut self, id: u32, continues: bool) -> Self {
        self.slot = Some((id, continues));
        self
    }

    pub fn with_dispatch_status(mut self, status: crate::DispatchStatus) -> Self {
        self.dispatch = Some(status);
        self
    }

    pub fn with_client(mut self, client: Client) -> Self {
        self.client = client.for_origin(self.endpoint.as_str());
        self
    }

    fn authenticate(&self, request: RequestBuilder) -> RequestBuilder {
        match self.provider {
            Provider::OpenAi if !self.key.is_empty() => request.bearer_auth(&self.key),
            Provider::Anthropic => request
                .secret(HeaderName::from_static("x-api-key"), "", &self.key)
                .header("anthropic-version", "2023-06-01"),
            Provider::Gemini => {
                request.secret(HeaderName::from_static("x-goog-api-key"), "", &self.key)
            }
            Provider::OpenAi => request,
        }
    }

    pub async fn models(&self) -> Result<Vec<String>, TransportError> {
        let url = append(&self.endpoint, &["models"])?;
        let response = send(self.authenticate(self.client.get(url)), self.headers).await?;
        let payload = json_response(response, self.idle).await?;
        let models = payload
            .get("data")
            .or_else(|| payload.get("models"))
            .and_then(Value::as_array)
            .ok_or(TransportError::InvalidResponse)?;
        Ok(models
            .iter()
            .filter_map(|row| {
                row.as_str()
                    .or_else(|| row["id"].as_str())
                    .or_else(|| row["name"].as_str())
            })
            .map(|name| name.strip_prefix("models/").unwrap_or(name).to_owned())
            .collect())
    }

    fn request(
        &self,
        completion: Completion<'_>,
        streaming: bool,
    ) -> Result<RequestBuilder, TransportError> {
        if completion.model.trim().is_empty() {
            return Err(TransportError::Model);
        }
        let (url, mut body) = match self.provider {
            Provider::OpenAi => openai::prepare(&self.endpoint, completion, streaming)?,
            Provider::Anthropic => anthropic::prepare(&self.endpoint, completion, streaming)?,
            Provider::Gemini => gemini::prepare(&self.endpoint, completion, streaming)?,
        };
        if let (Provider::OpenAi, Some((id, continues))) = (self.provider, self.slot) {
            body["id_slot"] = id.into();
            body["cache_prompt"] = continues.into();
        }
        let mut request = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string());
        if streaming {
            request = request.header("accept", "text/event-stream");
        }
        if let Some(status) = &self.dispatch {
            request = request.track_dispatch(status.clone());
        }
        Ok(self.authenticate(request))
    }

    pub async fn stream(&self, completion: Completion<'_>) -> Result<LlmStream, TransportError> {
        let response = send(self.request(completion, true)?, self.headers).await?;
        Ok(LlmStream::new(response, self.provider, self.idle))
    }

    pub async fn complete(&self, completion: Completion<'_>) -> Result<String, TransportError> {
        let response = send(self.request(completion, false)?, self.headers).await?;
        let payload = json_response(response, self.idle).await?;
        stream::text(self.provider, &payload, false)
    }
}

pub fn provider_client() -> Result<Client, TransportError> {
    crate::http_client::HttpClientSpec::new(crate::http_client::HttpPurpose::ModelProvider)
        .bypass_proxy()
        .refuse_redirects()
        .connect_timeout(crate::worker::DEFAULT_CONNECT_TIMEOUT)
        .build()
        .map_err(|_| TransportError::Connection)
}

pub fn parse_endpoint(raw: &str) -> Result<Url, TransportError> {
    let url = Url::parse(raw).map_err(|_| TransportError::Endpoint)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(TransportError::Endpoint);
    }
    Ok(url)
}

pub fn append(endpoint: &Url, segments: &[&str]) -> Result<Url, TransportError> {
    let mut url = endpoint.clone();
    url.path_segments_mut()
        .map_err(|_| TransportError::Endpoint)?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

pub async fn send(request: RequestBuilder, timeout: Duration) -> Result<Response, TransportError> {
    let response = tokio::time::timeout(timeout, request.send())
        .await
        .map_err(|_| TransportError::HeadersTimeout)?
        .map_err(|error| {
            if error.denied().is_some() {
                TransportError::Refused
            } else {
                TransportError::Connection
            }
        })?;
    if !response.status().is_success() {
        return Err(TransportError::Rejected(response.status().as_u16()));
    }
    Ok(response)
}

pub async fn json_response(
    mut response: Response,
    timeout: Duration,
) -> Result<Value, TransportError> {
    tokio::time::timeout(timeout, async {
        let mut data = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| TransportError::Connection)?
        {
            if data.len().saturating_add(chunk.len()) > RESPONSE_LIMIT {
                return Err(TransportError::Limit);
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).map_err(|_| TransportError::InvalidResponse)
    })
    .await
    .map_err(|_| TransportError::IdleTimeout)?
}
