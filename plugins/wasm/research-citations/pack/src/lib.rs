use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct ResearchCitations;

export_pack!(ResearchCitations);

use research_citations as lib;
use serde_json::json;
impl Pack for ResearchCitations {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "parse" {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid research-citations input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;
        Outcome::of(&json!({"result":lib::records(document).ok_or_else(invalid)?}))
    }
}
