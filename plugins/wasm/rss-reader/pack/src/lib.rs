use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct RssReader;

export_pack!(RssReader);

use rss_reader as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    interests: Vec<String>,
}
impl Pack for RssReader {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if !matches!(request.action.as_str(), "digest" | "fetch") {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { mut interests } = input(request)?;
        let invalid = || PackError::invalid("invalid rss-reader input");

        let mut feeds = Vec::new();
        let mut warnings = vec![];
        if let Some(q) = request.input["topic"].as_str() {
            interests.extend(host.graph_search(q, &[], 50)?.into_iter().map(|n| n.title))
        }
        if request.action == "fetch" {
            let urls = request.input["urls"]
                .as_array()
                .filter(|v| !v.is_empty() && v.len() <= 32)
                .ok_or_else(invalid)?;
            for (index, url) in urls.iter().enumerate() {
                let response = host.http_fetch(&lattice_pack_sdk::HttpRequest {
                    method: "GET".into(),
                    url: url.as_str().unwrap_or_default().to_owned(),
                    ..Default::default()
                });
                if let Some(xml) = response
                    .ok()
                    .filter(|r| r.status == 200)
                    .and_then(|r| String::from_utf8(r.body.0).ok())
                {
                    for reason in lib::issues(&xml) {
                        warnings.push(json!({"index":index,"reason":reason}))
                    }
                    feeds.push(xml)
                } else {
                    warnings.push(json!({"index":index,"reason":"fetch or UTF-8 failure"}))
                }
            }
        }

        for (index, file) in request
            .blobs
            .iter()
            .filter(|f| f.slot == "feed")
            .enumerate()
        {
            let bytes = lattice_pack_sdk::read_all(host, file, 16000000)?;
            if let Ok(xml) = String::from_utf8(bytes) {
                for reason in lib::issues(&xml) {
                    warnings.push(json!({"index":index,"reason":reason}))
                }
                feeds.push(xml)
            } else {
                warnings.push(json!({"index":index,"reason":"invalid UTF-8"}))
            }
        }
        let refs = feeds.iter().map(String::as_str).collect::<Vec<_>>();
        let interests = interests.iter().map(String::as_str).collect::<Vec<_>>();
        let d = lib::clustered(&refs, &interests).ok_or_else(invalid)?;
        let articles=d.values().map(|a|json!({"title":a.title,"excerpt":a.excerpt,"sources":a.sources,"topics":a.topics,"trust":"web"})).collect::<Vec<_>>();
        if request.action == "fetch" || !warnings.is_empty() {
            return Outcome::of(&json!({"result":articles,"warnings":warnings}));
        }
        Outcome::of(&json!({"result":articles}))
    }
}
