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
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if matches!(
            request.action.as_str(),
            "read" | "arrange" | "render" | "rhythm"
        ) {
            #[derive(Deserialize)]
            struct Edit {
                note: Option<String>,
                semitones: Option<i8>,
                stretch: Option<(u32, u32)>,
            }
            let Edit {
                note,
                semitones,
                stretch,
            } = input(request)?;
            let invalid = || PackError::invalid("invalid SMF or arrangement");
            let bytes = lattice_pack_sdk::read_all(
                host,
                request.blob("document").ok_or_else(invalid)?,
                16000000,
            )?;
            let note = match note {
                Some(id) => host.graph_node(&id)?.id,
                None => String::new(),
            };
            let mut sketch = lib::arrange(
                &bytes,
                note,
                semitones.unwrap_or_default(),
                stretch.unwrap_or((1, 1)),
            )
            .ok_or_else(invalid)?;
            if request.action == "rhythm" {
                let percent = request.input["percent"]
                    .as_u64()
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or_else(invalid)?;
                lib::swing(&mut sketch, percent).ok_or_else(invalid)?;
            }
            let out = Outcome::of(
                &json!({"result":{"tracks":sketch.smf.tracks.iter().map(Vec::len).collect::<Vec<_>>(),"note":sketch.graph_note}}),
            )?;
            if request.action == "read" {
                return Ok(out);
            }
            return Ok(out.with_file(
                "sequence.mid",
                "audio/midi",
                lib::render(&sketch).ok_or_else(invalid)?,
            ));
        }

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
