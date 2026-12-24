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
        if request.action != "digest" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { interests } = input(request)?;
        let invalid = || PackError::invalid("invalid rss-reader input");
        let mut feeds = Vec::new();
        for file in request.blobs.iter().filter(|f| f.slot == "feed") {
            let bytes = lattice_pack_sdk::read_all(host, file, 16000000)?;
            if let Ok(xml) = String::from_utf8(bytes) {
                feeds.push(xml)
            }
        }
        let refs = feeds.iter().map(String::as_str).collect::<Vec<_>>();
        let interests = interests.iter().map(String::as_str).collect::<Vec<_>>();
        let d = lib::clustered(&refs, &interests).ok_or_else(invalid)?;
        let articles=d.values().map(|a|json!({"title":a.title,"excerpt":a.excerpt,"sources":a.sources,"topics":a.topics,"trust":"web"})).collect::<Vec<_>>();
        Outcome::of(&json!({"result":articles}))
    }
}
