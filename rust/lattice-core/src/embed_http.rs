use std::time::Duration;

use reqwest::{Client, Url};
use serde_json::{json, Value};

use crate::embeddings::FallbackTextEmbedder;
use lattice_inference::embedding_contract::EmbeddingIndexContract;
use lattice_inference::llm_http::{
    append, json_response, parse_endpoint, provider_client, send, TransportError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Ollama,
    OpenAi,
}

pub enum Embedder {
    Hash(FallbackTextEmbedder),
    Http(HttpEmbedder),
}

pub struct HttpEmbedder {
    client: Client,
    endpoint: Url,
    protocol: Protocol,
    model: String,
    key: String,
    dimension: Option<usize>,
    timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct Embeddings {
    pub contract: EmbeddingIndexContract,
    pub vectors: Vec<Vec<f64>>,
}

impl Embeddings {
    pub fn worker_payload(self) -> Value {
        json!({"vectors": self.vectors, "model_id": self.contract.model_id,
            "dim": self.contract.dimension, "provider": self.contract.provider,
            "contract": self.contract})
    }
}

impl Embedder {
    pub fn from_env() -> Option<Result<Self, TransportError>> {
        let provider = std::env::var("LATTICEAI_EMBEDDING_PROVIDER").ok()?;
        let protocol = match provider.trim().to_ascii_lowercase().as_str() {
            "hash" => return Some(Ok(Self::Hash(FallbackTextEmbedder::from_env()))),
            "ollama" => Protocol::Ollama,
            "openai" | "openai-compatible" | "openai_compatible" => Protocol::OpenAi,
            _ => return None,
        };
        let default_url = match protocol {
            Protocol::Ollama => "http://127.0.0.1:11434",
            Protocol::OpenAi => "https://api.openai.com/v1",
        };
        let default_model = match protocol {
            Protocol::Ollama => "nomic-embed-text",
            Protocol::OpenAi => "text-embedding-3-small",
        };
        let value = |name, default: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| default.into())
        };
        let endpoint = value("LATTICEAI_EMBEDDING_BASE_URL", default_url);
        let model = value("LATTICEAI_EMBEDDING_MODEL", default_model);
        let key = value("LATTICEAI_EMBEDDING_API_KEY", "");
        let dimension = value("LATTICEAI_VECTOR_DIM", "")
            .parse()
            .ok()
            .filter(|&dim| dim > 0);
        let timeout = lattice_inference::worker::deadline_from_env(
            "LATTICEAI_EMBEDDING_TIMEOUT",
            Duration::from_secs(30),
        );
        Some(HttpEmbedder::new(protocol, &endpoint, model, key, dimension, timeout).map(Self::Http))
    }

    pub fn contract(&self) -> EmbeddingIndexContract {
        match self {
            Self::Http(http) => http.contract(http.dimension.unwrap_or(0)),
            Self::Hash(hash) => hash.contract(),
        }
    }

    pub async fn embed(&self, texts: &[String]) -> Result<Embeddings, TransportError> {
        match self {
            Self::Http(http) => http.embed(texts).await,
            Self::Hash(hash) => Ok(Embeddings {
                contract: hash.contract(),
                vectors: texts.iter().map(|text| hash.embed(text)).collect(),
            }),
        }
    }
}

impl HttpEmbedder {
    pub fn new(
        protocol: Protocol,
        endpoint: &str,
        model: impl Into<String>,
        key: impl Into<String>,
        dimension: Option<usize>,
        timeout: Duration,
    ) -> Result<Self, TransportError> {
        let model = model.into();
        if model.trim().is_empty() {
            return Err(TransportError::Model);
        }
        Ok(Self {
            client: provider_client()?,
            endpoint: parse_endpoint(endpoint)?,
            protocol,
            model,
            key: key.into(),
            dimension,
            timeout,
        })
    }

    async fn post(&self, path: &[&str], body: Value) -> Result<Value, TransportError> {
        let url = append(&self.endpoint, path)?;
        let mut request = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string());
        if !self.key.is_empty() {
            request = request.bearer_auth(&self.key);
        }
        let response = send(request, self.timeout).await?;
        json_response(response, self.timeout).await
    }

    pub async fn embed(&self, texts: &[String]) -> Result<Embeddings, TransportError> {
        if texts.is_empty() {
            return Ok(Embeddings {
                contract: self.contract(self.dimension.unwrap_or(0)),
                vectors: vec![],
            });
        }
        let input: Vec<&str> = texts
            .iter()
            .map(|text| {
                let end = if text.is_ascii() {
                    text.len().min(50_000)
                } else {
                    text.char_indices()
                        .nth(50_000)
                        .map_or(text.len(), |(index, _)| index)
                };
                &text[..end]
            })
            .collect();
        let vectors = match self.protocol {
            Protocol::Ollama => {
                match self
                    .post(
                        &["api", "embed"],
                        json!({"model": self.model, "input": input}),
                    )
                    .await
                {
                    Ok(payload) => payload["embeddings"]
                        .as_array()
                        .ok_or(TransportError::InvalidResponse)?
                        .iter()
                        .map(vector)
                        .collect::<Result<Vec<_>, _>>()?,
                    Err(TransportError::Rejected(404)) => {
                        let mut rows = Vec::with_capacity(texts.len());
                        for text in input {
                            let payload = self
                                .post(
                                    &["api", "embeddings"],
                                    json!({"model": self.model, "prompt": text}),
                                )
                                .await?;
                            rows.push(vector(&payload["embedding"])?);
                        }
                        rows
                    }
                    Err(error) => return Err(error),
                }
            }
            Protocol::OpenAi => {
                let payload = self
                    .post(
                        &["embeddings"],
                        json!({"model": self.model, "input": input}),
                    )
                    .await?;
                let rows = payload["data"]
                    .as_array()
                    .ok_or(TransportError::InvalidResponse)?;
                let mut indexed = vec![None; texts.len()];
                for (position, row) in rows.iter().enumerate() {
                    let index = match row.get("index") {
                        Some(value) => value
                            .as_u64()
                            .and_then(|index| usize::try_from(index).ok())
                            .ok_or(TransportError::InvalidResponse)?,
                        None => position,
                    };
                    let slot = indexed
                        .get_mut(index)
                        .filter(|slot| slot.is_none())
                        .ok_or(TransportError::InvalidResponse)?;
                    *slot = Some(vector(&row["embedding"])?);
                }
                indexed
                    .into_iter()
                    .collect::<Option<Vec<_>>>()
                    .ok_or(TransportError::InvalidResponse)?
            }
        };
        let dimension = self
            .dimension
            .unwrap_or_else(|| vectors.first().map_or(0, Vec::len));
        if dimension == 0
            || vectors.len() != texts.len()
            || vectors.iter().any(|row| row.len() != dimension)
        {
            return Err(TransportError::InvalidResponse);
        }
        Ok(Embeddings {
            contract: self.contract(dimension),
            vectors,
        })
    }

    fn contract(&self, dimension: usize) -> EmbeddingIndexContract {
        let provider = match self.protocol {
            Protocol::Ollama => "ollama",
            Protocol::OpenAi => "openai",
        };
        let mut contract = EmbeddingIndexContract::from_semantic(
            provider,
            format!("{provider}:{}:{dimension}", self.model),
            dimension,
        );
        contract.passage_mode = "raw".into();
        contract.query_mode = "raw".into();
        contract
    }
}

fn vector(value: &Value) -> Result<Vec<f64>, TransportError> {
    let mut row = value
        .as_array()
        .ok_or(TransportError::InvalidResponse)?
        .iter()
        .map(|cell| {
            cell.as_f64()
                .filter(|value| value.is_finite())
                .ok_or(TransportError::InvalidResponse)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let norm = row.iter().fold(0.0_f64, |norm, value| norm.hypot(*value));
    if norm > 0.0 && norm.is_finite() {
        for value in &mut row {
            *value /= norm;
        }
    }
    Ok(row)
}
