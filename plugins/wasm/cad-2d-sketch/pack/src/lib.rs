use lattice_pack_sdk::{export_pack, Host, Outcome, Pack, PackError, PackResult, Request};

#[derive(Debug, Default)]
pub struct Cad2dSketch;

export_pack!(Cad2dSketch);

use cad_2d_sketch as lib;
use serde_json::json;
impl Pack for Cad2dSketch {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "lines" {
            return Err(PackError::invalid("unknown action"));
        }
        let invalid = || PackError::invalid("invalid cad-2d-sketch input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;
        Outcome::of(&json!({"result":lib::lines(document).ok_or_else(invalid)?}))
    }
}
