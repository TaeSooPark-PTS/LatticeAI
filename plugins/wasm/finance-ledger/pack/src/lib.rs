use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct FinanceLedger;

export_pack!(FinanceLedger);

use finance_ledger as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    evidence: String,
    payment: String,
    currency: String,
    rows: Vec<(String, String)>,
}
impl Pack for FinanceLedger {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "balance" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input {
            evidence,
            payment,
            currency,
            rows,
        } = input(request)?;
        let invalid = || PackError::invalid("invalid finance-ledger input");
        let rows = rows
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect::<Vec<_>>();
        let entry =
            lib::from_currency(&evidence, &rows, &payment, &currency).ok_or_else(invalid)?;
        let postings = entry
            .authoritative_local_record()
            .1
            .iter()
            .map(|p| (&p.account, p.signed_cents))
            .collect::<Vec<_>>();
        Outcome::of(&json!({"result":postings}))
    }
}
