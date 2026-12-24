use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct DiagramEngine;

export_pack!(DiagramEngine);

use diagram_engine as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    source: String,
}
impl Pack for DiagramEngine {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "layout" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { source } = input(request)?;
        let invalid = || PackError::invalid("invalid diagram-engine input");
        Outcome::of(&json!({"result":lib::Graph::mermaid(&source).ok_or_else(invalid)?.layout()}))
    }
}
