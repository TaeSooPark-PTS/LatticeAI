use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;
use lattice_render::RenderError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

use super::http::{detail, json_status, missing_fields, parse_json_object, require_user};
use super::McpState;

const PROTOCOL_VERSION: &str = "2024-11-05";
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const MAX_TIMEOUT_MS: u64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum McpTransport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub id: String,
    pub transport: McpTransport,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_schema")]
    pub input_schema: Value,
}

fn default_schema() -> Value {
    json!({"type": "object", "properties": {}})
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpClientError {
    NotFound(String),
    InvalidConfig(String),
    Timeout(String),
    Transport(String),
    Rpc(String),
}

impl McpClientError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::InvalidConfig(_) => StatusCode::BAD_REQUEST,
            Self::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
            Self::Transport(_) | Self::Rpc(_) => StatusCode::BAD_GATEWAY,
        }
    }
}

impl std::fmt::Display for McpClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(m)
            | Self::InvalidConfig(m)
            | Self::Timeout(m)
            | Self::Transport(m)
            | Self::Rpc(m) => f.write_str(m),
        }
    }
}

impl From<RenderError> for McpClientError {
    fn from(err: RenderError) -> Self {
        Self::Transport(err.to_string())
    }
}

pub struct McpClient;

impl McpClient {
    pub fn resolve_server(
        state: &McpState,
        server_id: &str,
        override_body: &Value,
    ) -> Result<McpServerConfig, McpClientError> {
        let timeout_ms = override_body
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(100, MAX_TIMEOUT_MS);
        if let Some(transport) = parse_override_transport(override_body) {
            return Ok(McpServerConfig {
                id: server_id.to_string(),
                transport,
                timeout_ms,
            });
        }
        let custom = state.load_custom();
        let combined = state.combined();
        let entry = custom
            .iter()
            .chain(combined.iter())
            .find(|item| item.get("id").and_then(Value::as_str) == Some(server_id))
            .ok_or_else(|| McpClientError::NotFound(format!("unknown MCP server '{server_id}'")))?;
        if let Some(transport) = parse_entry_transport(entry) {
            return Ok(McpServerConfig {
                id: server_id.to_string(),
                transport,
                timeout_ms,
            });
        }
        Err(McpClientError::InvalidConfig(format!(
            "MCP server '{server_id}' has no runnable stdio command or HTTP URL"
        )))
    }

    pub async fn discover(cfg: &McpServerConfig) -> Result<Vec<McpToolInfo>, McpClientError> {
        let result = Self::exchange(cfg, "tools/list", json!({})).await?;
        let tools = result
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(tools
            .into_iter()
            .filter_map(|item| {
                let obj = item.as_object()?;
                let name = obj.get("name").and_then(Value::as_str)?.trim().to_string();
                if name.is_empty() {
                    return None;
                }
                let description = obj
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let input_schema = obj
                    .get("inputSchema")
                    .or_else(|| obj.get("input_schema"))
                    .cloned()
                    .unwrap_or_else(default_schema);
                Some(McpToolInfo {
                    name,
                    description,
                    input_schema,
                })
            })
            .collect())
    }

    pub async fn call_tool(
        cfg: &McpServerConfig,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value, McpClientError> {
        Self::exchange(
            cfg,
            "tools/call",
            json!({
                "name": tool_name,
                "arguments": if arguments.is_object() { arguments } else { json!({}) },
            }),
        )
        .await
    }

    async fn exchange(
        cfg: &McpServerConfig,
        method: &str,
        params: Value,
    ) -> Result<Value, McpClientError> {
        let limit = Duration::from_millis(cfg.timeout_ms.clamp(100, MAX_TIMEOUT_MS));
        match &cfg.transport {
            McpTransport::Stdio { command, args, env } => {
                stdio_exchange(command, args, env, method, params, limit).await
            }
            McpTransport::Http { url, headers } => {
                http_exchange(url, headers, method, params, limit).await
            }
        }
    }
}

fn parse_env(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    match val {
        Some(Value::Object(map)) => {
            for (k, v) in map {
                if let Some(s) = v.as_str() {
                    env.insert(k.clone(), s.to_string());
                }
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let (Some(k), Some(v)) = (
                    item.get("name").and_then(Value::as_str),
                    item.get("value").and_then(Value::as_str),
                ) {
                    if !k.is_empty() && !v.is_empty() {
                        env.insert(k.to_string(), v.to_string());
                    }
                }
            }
        }
        _ => {}
    }
    env
}

fn string_vec(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_override_transport(body: &Value) -> Option<McpTransport> {
    if let Some(cmd) = body.get("command").and_then(Value::as_str) {
        let trimmed = cmd.trim();
        if !trimmed.is_empty() {
            return Some(McpTransport::Stdio {
                command: trimmed.to_string(),
                args: string_vec(body.get("args")),
                env: parse_env(body.get("env").or_else(|| body.get("env_vars"))),
            });
        }
    }
    if let Some(url) = body.get("url").and_then(Value::as_str) {
        let trimmed = url.trim();
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            return Some(McpTransport::Http {
                url: trimmed.to_string(),
                headers: parse_env(body.get("headers")),
            });
        }
    }
    None
}

fn parse_entry_transport(entry: &Value) -> Option<McpTransport> {
    if let Some(t) = parse_override_transport(entry) {
        return Some(t);
    }
    if let Some(url) = entry
        .get("endpoint")
        .or_else(|| entry.get("connector_url"))
        .and_then(Value::as_str)
    {
        let trimmed = url.trim();
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            return Some(McpTransport::Http {
                url: trimmed.to_string(),
                headers: parse_env(entry.get("headers")),
            });
        }
    }
    None
}

async fn stdio_exchange(
    command: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    method: &str,
    params: Value,
    limit: Duration,
) -> Result<Value, McpClientError> {
    let launch = crate::isolated::prepare(command, args, env)
        .map_err(|e| McpClientError::InvalidConfig(e.to_string()))?;
    let mut cmd = Command::from(launch.command);
    cmd.kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| McpClientError::Transport(format!("spawn {command}: {e}")))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| McpClientError::Transport("missing child stdin".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| McpClientError::Transport("missing child stdout".into()))?;
    let mut reader = BufReader::new(stdout.take(8 * 1024 * 1024)).lines();

    let exchange_fut = async {
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "lattice-platform", "version": crate::VERSION},
            }
        });
        write_line(&mut stdin, &init_req).await?;
        let _ = read_response(&mut reader, 1).await?;

        let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        write_line(&mut stdin, &initialized).await?;

        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params,
        });
        write_line(&mut stdin, &call_req).await?;
        stdin.shutdown().await.ok();
        read_response(&mut reader, 2).await
    };

    let outcome = timeout(limit, exchange_fut).await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    match outcome {
        Ok(res) => res,
        Err(_) => Err(McpClientError::Timeout(format!(
            "MCP stdio request '{method}' timed out"
        ))),
    }
}

async fn write_line(
    stdin: &mut tokio::process::ChildStdin,
    payload: &Value,
) -> Result<(), McpClientError> {
    let encoded = serde_json::to_string(payload)
        .map_err(|e| McpClientError::Transport(format!("encode rpc: {e}")))?;
    stdin
        .write_all(encoded.as_bytes())
        .await
        .map_err(|e| McpClientError::Transport(format!("write stdin: {e}")))?;
    stdin
        .write_all(b"\n")
        .await
        .map_err(|e| McpClientError::Transport(format!("write newline: {e}")))?;
    stdin
        .flush()
        .await
        .map_err(|e| McpClientError::Transport(format!("flush stdin: {e}")))
}

async fn read_response(
    reader: &mut tokio::io::Lines<BufReader<tokio::io::Take<tokio::process::ChildStdout>>>,
    expected_id: i64,
) -> Result<Value, McpClientError> {
    while let Some(line) = reader
        .next_line()
        .await
        .map_err(|e| McpClientError::Transport(format!("read stdout: {e}")))?
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if msg.get("id").and_then(Value::as_i64) != Some(expected_id) {
            continue;
        }
        if let Some(err) = msg.get("error") {
            let text = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("MCP RPC error");
            return Err(McpClientError::Rpc(text.to_string()));
        }
        return Ok(msg.get("result").cloned().unwrap_or(json!({})));
    }
    Err(McpClientError::Transport(
        "MCP server closed stdout before replying".into(),
    ))
}

async fn http_exchange(
    url: &str,
    headers: &BTreeMap<String, String>,
    method: &str,
    params: Value,
    limit: Duration,
) -> Result<Value, McpClientError> {
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::McpServer,
    )
    .bypass_proxy()
    .timeout(limit)
    .build()
    .map_err(|e| McpClientError::Transport(e.to_string()))?
    .for_origin(url);

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "lattice-platform", "version": crate::VERSION},
        }
    });
    let _ = http_rpc_post(&client, url, headers, &init_req).await?;

    let req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": method,
        "params": params,
    });
    http_rpc_post(&client, url, headers, &req).await
}

async fn http_rpc_post(
    client: &lattice_egress::Client,
    url: &str,
    extra_headers: &BTreeMap<String, String>,
    payload: &Value,
) -> Result<Value, McpClientError> {
    let mut builder = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    for (k, v) in extra_headers {
        builder = if k.eq_ignore_ascii_case("authorization") {
            builder.secret(lattice_egress::header::AUTHORIZATION, "", v)
        } else {
            builder.header(k.as_str(), v.as_str())
        };
    }
    let resp = builder.json(payload).send().await.map_err(|e| {
        if e.is_timeout() {
            McpClientError::Timeout(format!("MCP HTTP timeout: {e}"))
        } else {
            McpClientError::Transport(format!("MCP HTTP error: {e}"))
        }
    })?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| McpClientError::Transport(format!("read response: {e}")))?;
    if !status.is_success() {
        return Err(McpClientError::Transport(format!(
            "MCP server HTTP {status}: {text}"
        )));
    }
    let parsed = parse_rpc_body(&text)?;
    if let Some(err) = parsed.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP RPC error");
        return Err(McpClientError::Rpc(msg.to_string()));
    }
    Ok(parsed.get("result").cloned().unwrap_or(json!({})))
}

fn parse_rpc_body(text: &str) -> Result<Value, McpClientError> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Ok(v);
    }
    for line in trimmed.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            let chunk = rest.trim();
            if let Ok(v) = serde_json::from_str::<Value>(chunk) {
                return Ok(v);
            }
        }
    }
    Err(McpClientError::Rpc("unreadable JSON-RPC response".into()))
}

pub(crate) async fn mcp_server_discover(
    State(state): State<McpState>,
    headers: HeaderMap,
    AxumPath(mcp_id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_user(&state.auth, &headers) {
        return resp;
    }
    let parsed = if body.is_empty() {
        json!({})
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let cfg = match McpClient::resolve_server(&state, &mcp_id, &parsed) {
        Ok(c) => c,
        Err(err) => return detail(err.status(), &err.to_string()),
    };
    match McpClient::discover(&cfg).await {
        Ok(tools) => {
            let mut out = OrderedMap::new();
            out.insert("status", json!("ok"));
            out.insert("server_id", json!(cfg.id));
            out.insert("count", json!(tools.len()));
            out.insert("tools", json!(tools));
            json_status(StatusCode::OK, &out)
        }
        Err(err) => detail(err.status(), &err.to_string()),
    }
}

pub(crate) async fn mcp_server_call(
    State(state): State<McpState>,
    headers: HeaderMap,
    AxumPath(mcp_id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    if let Err(resp) = require_user(&state.auth, &headers) {
        return resp;
    }
    let parsed = match parse_json_object(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let tool_name = parsed
        .get("tool")
        .or_else(|| parsed.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if tool_name.is_empty() {
        return missing_fields(&parsed, &["tool"]);
    }
    let arguments = parsed.get("arguments").cloned().unwrap_or(json!({}));
    let cfg = match McpClient::resolve_server(&state, &mcp_id, &parsed) {
        Ok(c) => c,
        Err(err) => return detail(err.status(), &err.to_string()),
    };
    match McpClient::call_tool(&cfg, tool_name, arguments).await {
        Ok(result) => {
            let mut out = OrderedMap::new();
            out.insert("status", json!("ok"));
            out.insert("server_id", json!(cfg.id));
            out.insert("tool", json!(tool_name));
            out.insert("result", result);
            json_status(StatusCode::OK, &out)
        }
        Err(err) => detail(err.status(), &err.to_string()),
    }
}
