use lattice_egress::header::HeaderName;
use lattice_egress::RequestBuilder;
use lattice_harness_api::model::BackendKind;
use lattice_harness_api::HarnessResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::{u64_at, ApiKey, HttpCore};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub backend: BackendKind,
    pub wire_model: String,
    pub size_bytes: u64,
    pub family: Option<String>,
    pub quantization: Option<String>,
}

#[derive(Clone)]
pub struct CatalogSource {
    pub kind: BackendKind,
    pub base_url: String,
    pub api_key: Option<ApiKey>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CatalogListing {
    pub entries: Vec<CatalogEntry>,
    pub degraded: Vec<String>,
}

fn text(value: &Value, path: &[&str]) -> Option<String> {
    let mut current = value;
    for key in path {
        current = current.get(key)?;
    }
    current
        .as_str()
        .map(str::to_string)
        .filter(|text| !text.is_empty())
}

pub fn parse_ollama_tags(value: &Value) -> Vec<CatalogEntry> {
    value
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let name = text(model, &["name"]).or_else(|| text(model, &["model"]))?;
            Some(CatalogEntry {
                backend: BackendKind::Ollama,
                wire_model: name,
                size_bytes: u64_at(model, &["size"]),
                family: text(model, &["details", "family"]),
                quantization: text(model, &["details", "quantization_level"]),
            })
        })
        .collect()
}

pub fn parse_model_list(kind: BackendKind, value: &Value) -> Vec<CatalogEntry> {
    value
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            Some(CatalogEntry {
                backend: kind,
                wire_model: text(model, &["id"])?,
                size_bytes: 0,
                family: None,
                quantization: None,
            })
        })
        .collect()
}

async fn authorize(
    kind: BackendKind,
    builder: RequestBuilder,
    key: Option<&ApiKey>,
) -> HarnessResult<RequestBuilder> {
    let Some(key) = key else {
        return Ok(builder);
    };
    let secret = key.resolve().await?;
    Ok(if kind == BackendKind::Anthropic {
        builder
            .secret(HeaderName::from_static("x-api-key"), "", secret.expose())
            .header("anthropic-version", "2023-06-01")
    } else {
        builder.bearer_auth(secret.expose())
    })
}

pub async fn list_source(source: &CatalogSource) -> HarnessResult<Vec<CatalogEntry>> {
    let core = HttpCore::new("catalog", &source.base_url, 5_000)?;
    let path = match source.kind {
        BackendKind::Ollama => "/api/tags",
        _ => "/v1/models",
    };
    let builder = authorize(
        source.kind,
        core.client.get(core.url(path)),
        source.api_key.as_ref(),
    )
    .await?;
    let value = core.json(builder, &[]).await?;
    Ok(match source.kind {
        BackendKind::Ollama => parse_ollama_tags(&value),
        kind => parse_model_list(kind, &value),
    })
}

pub async fn list_all(sources: &[CatalogSource]) -> CatalogListing {
    let mut listing = CatalogListing::default();
    for source in sources {
        match list_source(source).await {
            Ok(entries) => listing.entries.extend(entries),
            Err(error) => listing
                .degraded
                .push(format!("{:?} at {}: {error}", source.kind, source.base_url)),
        }
    }
    listing
        .entries
        .sort_by(|left, right| left.wire_model.cmp(&right.wire_model));
    listing
}
