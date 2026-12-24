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
    fps: Option<f64>,
}
impl Pack for NleInterchange {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if !matches!(request.action.as_str(), "import" | "export" | "decode") {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { format, fps } = input(request)?;
        let fps = fps.unwrap_or(24.);
        let invalid = || PackError::invalid("invalid nle-interchange input");
        let format = match format.as_str() {
            "edl" => lib::Format::Edl,
            "otio" => lib::Format::Otio,
            "fcpxml" => lib::Format::Fcpxml,
            _ => return Err(invalid()),
        };

        if request.action == "export" {
            let mut cuts = vec![];
            let mut warnings = vec![];
            for (index, v) in request.input["cuts"]
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .enumerate()
            {
                match serde_json::from_value::<lib::Cut>(v.clone()) {
                    Ok(c) if c.length > 0 && c.source.checked_add(c.length).is_some() => {
                        cuts.push(c)
                    }
                    _ => warnings.push(json!({"index":index,"reason":"invalid cut"})),
                }
            }
            if cuts.is_empty() {
                return Err(invalid());
            }
            let data = lib::encode_at(&cuts, format, fps).ok_or_else(invalid)?;
            let (name, mime) = match format {
                lib::Format::Edl => ("timeline.edl", "text/plain"),
                lib::Format::Otio => ("timeline.otio", "application/json"),
                lib::Format::Fcpxml => ("timeline.fcpxml", "application/xml"),
            };
            let mut output = json!({"result":cuts.len()});
            if !warnings.is_empty() {
                output["warnings"] = json!(warnings)
            }
            return Ok(Outcome::json(output).with_file(name, mime, data.into_bytes()));
        }
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;

        if request.action == "decode" {
            let mut cuts = lib::decode_at(document, format, fps)
                .or_else(|| {
                    let timeline = lib::timeline(document, format, fps)?;
                    let cuts = timeline
                        .items
                        .into_iter()
                        .filter(|i| i.kind != "Transition")
                        .map(|i| lib::Cut {
                            source: i.source,
                            length: i.length,
                            marker: i.name,
                            caption: String::new(),
                            graph: String::new(),
                        })
                        .collect::<Vec<_>>();
                    (!cuts.is_empty()).then_some(cuts)
                })
                .ok_or_else(invalid)?;
            for (i, c) in cuts.iter_mut().enumerate() {
                if c.caption.is_empty() {
                    if let Some(t) = request.input["captions"].get(i).and_then(|v| v.as_str()) {
                        c.caption = t.into()
                    }
                }
            }
            return Outcome::of(&json!({"result":cuts}));
        }
        Outcome::of(&json!({"result":lib::timeline(document,format,fps).ok_or_else(invalid)?}))
    }
}
