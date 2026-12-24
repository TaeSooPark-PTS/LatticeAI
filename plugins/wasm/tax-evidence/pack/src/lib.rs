use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct TaxEvidence;

export_pack!(TaxEvidence);

use serde_json::json;
use tax_evidence as lib;
#[derive(Deserialize)]
struct Input {
    required: Vec<String>,
    evidence: String,
}
impl Pack for TaxEvidence {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "classify" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { required, evidence } = input(request)?;
        let invalid = || PackError::invalid("invalid tax-evidence input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;
        let keys = required.iter().map(String::as_str).collect::<Vec<_>>();
        let docs = [lib::Document {
            bytes: document.as_bytes(),
            text: document,
            evidence: &evidence,
        }];
        let p = lib::prepare(&docs, &keys, true).ok_or_else(invalid)?;
        Outcome::of(
            &json!({"result":{"category":p.index.first().ok_or_else(invalid)?.category,"missing":p.missing}}),
        )
    }
}
