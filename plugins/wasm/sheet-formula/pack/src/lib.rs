use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct SheetFormula;

export_pack!(SheetFormula);

use serde_json::json;
use sheet_formula as lib;
#[derive(Deserialize)]
struct Input {
    function: String,
    values: Vec<f64>,
}
impl Pack for SheetFormula {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "calculate" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { function, values } = input(request)?;
        let invalid = || PackError::invalid("invalid sheet-formula input");
        Outcome::of(&json!({"result":lib::calculate(&function,&values).ok_or_else(invalid)?}))
    }
}
