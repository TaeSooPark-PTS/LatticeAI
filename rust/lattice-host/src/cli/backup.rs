use lattice_egress::Method;
use serde_json::json;

use super::{body, failure, print_json, usage, Args, Gateway, Result};

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    let words: Vec<_> = args.positionals.iter().map(String::as_str).collect();
    let value = match words.as_slice() {
        [] | ["create"] => {
            gateway
                .json(body(
                    gateway.request(Method::POST, "/api/knowledge-graph/backup"),
                    &json!({}),
                ))
                .await?
        }
        ["verify", ..] if words.len() <= 2 => {
            let path = match words.get(1) {
                Some(path) => path.to_string(),
                None => {
                    let health = gateway
                        .json(gateway.request(Method::GET, "/api/knowledge-graph/backup-health"))
                        .await?;
                    health["latest"]
                        .as_str()
                        .ok_or_else(|| failure("no backup is available to verify"))?
                        .to_owned()
                }
            };
            gateway
                .json(body(
                    gateway.request(Method::POST, "/api/knowledge-graph/archive/verify"),
                    &json!({"path": path}),
                ))
                .await?
        }
        _ => return Err(usage("expected backup create or verify [path]")),
    };
    print_json(&value);
    Ok(())
}
