use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct VectorPrepress;

export_pack!(VectorPrepress);

use serde_json::json;
use vector_prepress as lib;
#[derive(Deserialize)]
struct Input {
    curve: [[f64; 2]; 4],
    t: f64,
}
impl Pack for VectorPrepress {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "split" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { curve, t } = input(request)?;
        let invalid = || PackError::invalid("invalid vector-prepress input");
        Outcome::of(&json!({"result":lib::split(curve,t).ok_or_else(invalid)?}))
    }
}
