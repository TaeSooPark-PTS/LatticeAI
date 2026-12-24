use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct ContractDiff;

export_pack!(ContractDiff);

use contract_diff as lib;
use serde_json::json;
impl Pack for ContractDiff {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "compare" {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid contract-diff input");
        let base =
            lattice_pack_sdk::read_all(host, request.blob("base").ok_or_else(invalid)?, 16000000)?;
        let base = std::str::from_utf8(&base).map_err(|_| invalid())?;
        let draft =
            lattice_pack_sdk::read_all(host, request.blob("draft").ok_or_else(invalid)?, 16000000)?;
        let draft = std::str::from_utf8(&draft).map_err(|_| invalid())?;
        let a = lib::clauses(base).ok_or_else(invalid)?;
        let b = lib::clauses(draft).ok_or_else(invalid)?;
        let changes=lib::compare(&a,&b).iter().map(|d|json!({"clause":d.clause,"before":d.before,"after":d.after,"obligations":d.obligations,"deadline":match d.deadline{lib::Deadline::Undecided=>None,lib::Deadline::ProposeReminder(s)=>Some(s)}})).collect::<Vec<_>>();
        Outcome::of(&json!({"result":changes}))
    }
}
