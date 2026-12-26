use lattice_egress::Method;
use serde_json::json;

use super::{body, print_json, usage, Args, Gateway, Result};

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    let words: Vec<_> = args.positionals.iter().map(String::as_str).collect();
    let request = match words.as_slice() {
        [] | ["list"] => gateway.request(Method::GET, "/models"),
        ["load", id] => body(
            gateway.request(Method::POST, "/models/load"),
            &json!({"model_id": id}),
        ),
        ["unload", id] => {
            if id
                .split('/')
                .any(|segment| matches!(segment, "" | "." | ".."))
            {
                return Err(usage("invalid model ID"));
            }
            let mut url = gateway.origin.clone();
            url.path_segments_mut()
                .expect("HTTP origin")
                .extend(["models", "unload"])
                .extend(id.split('/'));
            gateway.at(Method::DELETE, url)
        }
        _ => return Err(usage("expected models list, load <id> or unload <id>")),
    };
    print_json(&gateway.json(request).await?);
    Ok(())
}

pub async fn index(gateway: &Gateway, args: &Args) -> Result {
    let words: Vec<_> = args.positionals.iter().map(String::as_str).collect();
    let request = match words.as_slice() {
        [] | ["status"] => gateway.request(Method::GET, "/api/index/status"),
        ["drain"] => body(
            gateway.request(Method::POST, "/api/index/drain"),
            &json!({}),
        ),
        _ => return Err(usage("expected index status or drain")),
    };
    print_json(&gateway.json(request).await?);
    Ok(())
}
