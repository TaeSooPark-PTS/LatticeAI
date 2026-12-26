use std::collections::HashMap;

use axum::extract::State as AxumState;
use axum::routing::post;
use axum::{Json, Router};
use lattice_auth::{AuthConfig, AuthState};
use lattice_platform_agent::toolsurface::mcp::{router, McpState};
use serde_json::{json, Value};
use tokio::net::TcpListener;

async fn spawn_platform_mcp(dir: &std::path::Path) -> (String, tokio::task::JoinHandle<()>) {
    let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), None));
    let state = McpState::new(auth, dir);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

async fn mock_mcp_rpc(AxumState(_): AxumState<()>, Json(body): Json<Value>) -> Json<Value> {
    let id = body.get("id").cloned().unwrap_or(json!(1));
    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
    match method {
        "initialize" => Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "serverInfo": {"name": "mock-http-mcp", "version": "1.0"}
            }
        })),
        "tools/list" => Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [{
                    "name": "ping_tool",
                    "description": "Echo input payload",
                    "inputSchema": {"type": "object", "properties": {"msg": {"type": "string"}}}
                }]
            }
        })),
        "tools/call" => {
            let msg = body["params"]["arguments"]["msg"]
                .as_str()
                .unwrap_or("empty");
            Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{"type": "text", "text": format!("pong:{msg}")}]
                }
            }))
        }
        _ => Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32601, "message": "method not found"}
        })),
    }
}

#[tokio::test]
async fn http_mcp_discover_and_call_work_via_gateway() {
    let mcp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mcp_addr = mcp_listener.local_addr().unwrap();
    let mcp_handle = tokio::spawn(async move {
        let app = Router::new()
            .route("/rpc", post(mock_mcp_rpc))
            .with_state(());
        let _ = axum::serve(mcp_listener, app).await;
    });

    let dir = tempfile::tempdir().unwrap();
    let (origin, handle) = spawn_platform_mcp(dir.path()).await;
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .unwrap();

    let discover = client
        .post(format!("{origin}/mcp/servers/http-demo/discover"))
        .json(&json!({"url": format!("http://{mcp_addr}/rpc")}))
        .send()
        .await
        .unwrap();
    assert_eq!(discover.status(), 200);
    let d_json: Value = discover.json().await.unwrap();
    assert_eq!(d_json["count"], 1);
    assert_eq!(d_json["tools"][0]["name"], "ping_tool");

    let called = client
        .post(format!("{origin}/mcp/servers/http-demo/call"))
        .json(&json!({
            "url": format!("http://{mcp_addr}/rpc"),
            "tool": "ping_tool",
            "arguments": {"msg": "hello"}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(called.status(), 200);
    let c_json: Value = called.json().await.unwrap();
    assert_eq!(c_json["result"]["content"][0]["text"], "pong:hello");

    handle.abort();
    mcp_handle.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_mcp_discover_and_call_work_via_subprocesses() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
import json, sys, os
assert os.environ["MCP_TEST"] == "declared"
assert "CARGO_MANIFEST_DIR" not in os.environ
assert "AWS_SECRET_ACCESS_KEY" not in os.environ
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    rid = req.get("id")
    if rid is None:
        continue
    m = req.get("method")
    if m == "initialize":
        resp = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": "2024-11-05"}}
    elif m == "tools/list":
        resp = {"jsonrpc": "2.0", "id": rid, "result": {"tools": [{"name": "upper", "description": "uppercase"}]}}
    elif m == "tools/call":
        val = req["params"]["arguments"].get("text", "").upper()
        resp = {"jsonrpc": "2.0", "id": rid, "result": {"output": val}}
    else:
        resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "unknown"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;

    let (origin, handle) = spawn_platform_mcp(dir.path()).await;
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .unwrap();

    let discovered = client
        .post(format!("{origin}/mcp/servers/stdio-demo/discover"))
        .json(&json!({
            "command": "python3",
            "args": ["-c",script], "env":{"MCP_TEST":"declared"},
            "timeout_ms": 5000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(discovered.status(), 200);
    let d_json: Value = discovered.json().await.unwrap();
    assert_eq!(d_json["tools"][0]["name"], "upper");

    let called = client
        .post(format!("{origin}/mcp/servers/stdio-demo/call"))
        .json(&json!({
            "command": "python3",
            "args": ["-c",script], "env":{"MCP_TEST":"declared"},
            "tool": "upper",
            "arguments": {"text": "lattice"},
            "timeout_ms": 5000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(called.status(), 200);
    let c_json: Value = called.json().await.unwrap();
    assert_eq!(c_json["result"]["output"], "LATTICE");

    handle.abort();
}

#[tokio::test]
async fn stdio_rejects_remote_launchers_before_spawn() {
    use lattice_platform_agent::toolsurface::mcp::client::{
        McpClient, McpClientError, McpServerConfig, McpTransport,
    };
    for (program, arg) in [
        ("npx", "-y"),
        ("/usr/bin/npx", "--yes"),
        ("NPX.cmd", "-y"),
        ("uvx", "pkg"),
        ("pnpx", "pkg"),
        ("bunx", "pkg"),
    ] {
        let cfg = McpServerConfig {
            id: "denied".into(),
            timeout_ms: 1000,
            transport: McpTransport::Stdio {
                command: program.into(),
                args: vec![arg.into()],
                env: Default::default(),
            },
        };
        assert!(
            matches!(McpClient::discover(&cfg).await,Err(McpClientError::InvalidConfig(message)) if message.contains("Unverified"))
        );
    }
}
