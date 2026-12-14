use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::tools::desktop::bridge_url;
use crate::tools::sandbox::ToolError;

const BRIDGE_TIMEOUT: Duration = Duration::from_secs(10);

pub fn bridge_configured() -> bool {
    matches!(bridge_url(), Ok(Some(_)))
}

fn client() -> Result<reqwest::Client, ToolError> {
    lattice_base::inference::http_client::HttpClientSpec::new(
        lattice_base::inference::http_client::HttpPurpose::LocalBridge,
    )
    .timeout(BRIDGE_TIMEOUT)
    .build()
    .map_err(|err| ToolError::tool(err.to_string()))
}

async fn decode(response: reqwest::Response, route: &str) -> Result<Value, ToolError> {
    let status = response.status();
    let bytes = response.bytes().await.map_err(|err| {
        ToolError::tool(format!(
            "computer bridge {route} response unreadable: {err}"
        ))
    })?;
    if !status.is_success() {
        return Err(ToolError::tool(format!(
            "computer bridge {route} returned {}: {}",
            status.as_u16(),
            String::from_utf8_lossy(&bytes).trim()
        )));
    }
    serde_json::from_slice(&bytes).map_err(|err| {
        ToolError::tool(format!(
            "computer bridge {route} returned invalid JSON: {err}"
        ))
    })
}

pub(super) async fn bridge_get(route: &str) -> Result<Option<Value>, ToolError> {
    let Some(base) = bridge_url()? else {
        return Ok(None);
    };
    let response = client()?
        .get(format!("{base}{route}"))
        .send()
        .await
        .map_err(|err| ToolError::tool(format!("computer bridge {route} failed: {err}")))?;
    decode(response, route).await.map(Some)
}

pub fn pointer_payload(tool: &str, args: &Map<String, Value>) -> Value {
    let mut payload = args.clone();
    let action = tool.trim_start_matches("computer_");
    payload.insert("action".into(), json!(action));
    Value::Object(payload)
}

pub async fn bridge_act(payload: Value) -> Result<Value, ToolError> {
    let base = bridge_url()?
        .ok_or_else(|| ToolError::tool("LATTICEAI_COMPUTER_BRIDGE_URL is not configured."))?;
    let response = client()?
        .post(format!("{base}/ui/act"))
        .header("content-type", "application/json")
        .body(serde_json::to_vec(&payload).map_err(|e| ToolError::tool(e.to_string()))?)
        .send()
        .await
        .map_err(|err| ToolError::tool(format!("computer bridge /ui/act failed: {err}")))?;
    let parsed = decode(response, "/ui/act").await?;
    let mut merged = payload.as_object().cloned().unwrap_or_default();
    if let Value::Object(extra) = parsed {
        merged.extend(extra);
    }
    merged.insert("mode".into(), json!("bridge"));
    Ok(Value::Object(merged))
}
