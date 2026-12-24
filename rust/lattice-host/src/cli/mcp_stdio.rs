use std::io::{self, BufRead, Read, Write};

use lattice_egress::{Method, StatusCode};
use serde_json::{json, Value};

use super::{failure, usage, Args, Gateway, Result};

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    if !args.positionals.is_empty() {
        return Err(usage("mcp-stdio takes no positional arguments"));
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        let max = 2 * 1024 * 1024;
        let read = (&mut input)
            .take(max + 1)
            .read_until(b'\n', &mut line)
            .map_err(failure)?;
        if read == 0 {
            return Ok(());
        }
        if read as u64 > max {
            return Err(failure("MCP frame exceeds 2 MiB"));
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let rpc = serde_json::from_slice::<Value>(&line).ok();
        let request = gateway
            .request(Method::POST, "/mcp")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(line);
        let answer = match gateway.send(request).await {
            Ok(response)
                if response.status() == StatusCode::ACCEPTED
                    || response.status() == StatusCode::NO_CONTENT =>
            {
                continue
            }
            Ok(response) => {
                let bytes = response.bytes().await.map_err(failure)?;
                serde_json::from_slice(&bytes).map_err(failure)?
            }
            Err(error) => {
                if let Some(request) = rpc
                    .as_ref()
                    .filter(|request| request.is_object() && request.get("id").is_none())
                {
                    eprintln!("MCP notification {}: {}", request["method"], error.1);
                    continue;
                }
                let id = rpc
                    .as_ref()
                    .and_then(|request| request.get("id"))
                    .cloned()
                    .unwrap_or(Value::Null);
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": error.1}})
            }
        };
        writeln!(output, "{answer}").map_err(failure)?;
        output.flush().map_err(failure)?;
    }
}
