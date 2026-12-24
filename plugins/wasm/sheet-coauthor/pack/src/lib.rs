use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct SheetCoauthor;

export_pack!(SheetCoauthor);

use serde_json::json;
use sheet_coauthor as lib;
#[derive(Deserialize)]
struct Input {
    instruction: String,
    revision: u64,
}
impl Pack for SheetCoauthor {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "draft" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input {
            instruction,
            revision,
        } = input(request)?;
        let invalid = || PackError::invalid("invalid sheet-coauthor input");
        let p = lib::propose(&instruction, revision, |_| false).ok_or_else(invalid)?;
        Outcome::of(&json!({"result":{"target":p.target,"value":p.value,"revision":p.revision}}))
    }
}
