use std::io::{self, Write};

use lattice_egress::Method;
use serde_json::{json, Value};

use super::{body, failure, print_json, usage, Args, Gateway, Result};

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    let message = args.positionals.join(" ");
    if message.trim().is_empty() {
        return Err(usage("missing chat prompt"));
    }
    let stream = args.has("--stream");
    let json_output = args.has("--json");
    let mut payload = json!({"message": message, "stream": stream, "source": "cli"});
    if args.has("--local-only") {
        payload["network_mode"] = json!("local_only");
    }
    let request = body(gateway.request(Method::POST, "/chat"), &payload);
    if !stream {
        let value = gateway.json(request).await?;
        if json_output {
            print_json(&value);
        } else {
            println!(
                "{}",
                value["response"]
                    .as_str()
                    .ok_or_else(|| failure("chat response has no answer"))?
            );
        }
        return Ok(());
    }

    let mut response = gateway
        .send(request.header("accept", "text/event-stream"))
        .await?;
    let mut pending = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        pending.extend_from_slice(&chunk);
        let mut consumed = 0;
        for line in pending.split_inclusive(|byte| *byte == b'\n') {
            if !line.ends_with(b"\n") {
                break;
            }
            consumed += line.len();
            let line = std::str::from_utf8(line)
                .map_err(failure)?
                .trim_end_matches(['\n', '\r']);
            let Some(data) = line.strip_prefix("data:").map(str::trim_start) else {
                continue;
            };
            if data == "[DONE]" {
                if !json_output {
                    println!();
                }
                return Ok(());
            }
            let value: Value = serde_json::from_str(data).map_err(failure)?;
            if json_output {
                print_json(&value);
            } else if let Some(chunk) = value["chunk"].as_str() {
                print!("{chunk}");
                io::stdout().flush().map_err(failure)?;
            }
            if let Some(error) = value["error"].as_str() {
                return Err(failure(gateway.redact(error)));
            }
        }
        pending.drain(..consumed);
        if pending.len() > 16 * 1024 * 1024 {
            return Err(failure("chat stream frame exceeded 16 MiB"));
        }
    }
    Err(failure("chat stream ended before [DONE]"))
}
