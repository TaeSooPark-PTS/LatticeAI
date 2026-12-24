use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct NleInterchange;

export_pack!(NleInterchange);

use nle_interchange as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    format: String,
    fps: f64,
}
impl Pack for NleInterchange {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "import" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { format, fps } = input(request)?;
        let invalid = || PackError::invalid("invalid nle-interchange input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;
        let format = match format.as_str() {
            "edl" => lib::Format::Edl,
            "otio" => lib::Format::Otio,
            "fcpxml" => lib::Format::Fcpxml,
            _ => return Err(invalid()),
        };
        Outcome::of(&json!({"result":lib::timeline(document,format,fps).ok_or_else(invalid)?}))
    }
}
