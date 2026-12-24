use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct FlamegraphDiff;

export_pack!(FlamegraphDiff);

use flamegraph_diff as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    commit: String,
}
impl Pack for FlamegraphDiff {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "compare" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { commit } = input(request)?;
        let invalid = || PackError::invalid("invalid flamegraph-diff input");
        let before = lattice_pack_sdk::read_all(
            host,
            request.blob("before").ok_or_else(invalid)?,
            16000000,
        )?;
        let before = std::str::from_utf8(&before).map_err(|_| invalid())?;
        let after =
            lattice_pack_sdk::read_all(host, request.blob("after").ok_or_else(invalid)?, 16000000)?;
        let after = std::str::from_utf8(&after).map_err(|_| invalid())?;
        Outcome::of(
            &json!({"result":lib::diff(&lib::collapsed(before).ok_or_else(invalid)?,&lib::collapsed(after).ok_or_else(invalid)?,&commit).ok_or_else(invalid)?}),
        )
    }
}
