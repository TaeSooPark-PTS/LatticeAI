use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct BroadcastCaptions;

export_pack!(BroadcastCaptions);

use broadcast_captions as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    text: String,
}
impl Pack for BroadcastCaptions {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "encode" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { text } = input(request)?;
        let invalid = || PackError::invalid("invalid broadcast-captions input");
        Outcome::of(&json!({"result":lib::cea608_pairs(&text).ok_or_else(invalid)?}))
    }
}
