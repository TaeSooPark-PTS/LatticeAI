use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct MidiArranger;

export_pack!(MidiArranger);

use midi_arranger as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    tonic: u8,
    degrees: Vec<u8>,
    broken: bool,
}
impl Pack for MidiArranger {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "progression" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input {
            tonic,
            degrees,
            broken,
        } = input(request)?;
        let invalid = || PackError::invalid("invalid midi-arranger input");
        let data = lib::progression(tonic, &degrees, broken).ok_or_else(invalid)?;
        Ok(Outcome::of(&json!({"result":degrees.len()}))?.with_file(
            "sequence.mid",
            "audio/midi",
            data,
        ))
    }
}
