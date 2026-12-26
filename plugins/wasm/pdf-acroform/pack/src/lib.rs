use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct PdfAcroform;

export_pack!(PdfAcroform);

use pdf_acroform as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    values: Vec<(String, String, String)>,
    flatten: bool,
}
impl Pack for PdfAcroform {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action == "fields" {
            let blob = request
                .blob("document")
                .ok_or_else(|| PackError::invalid("missing PDF"))?;
            let bytes = lattice_pack_sdk::read_all(host, blob, 16000000)?;
            let (entries, warnings) =
                lib::binary::inspect(&bytes).map_err(|e| PackError::invalid(e.to_string()))?;
            return Outcome::of(
                &json!({"warnings":warnings,"result":entries.iter().map(|e|json!({"name":e.name,"required":e.required,"radio":e.radio})).collect::<Vec<_>>() }),
            );
        }

        if request.action != "fill" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { values, flatten } = input(request)?;
        let invalid = || PackError::invalid("invalid pdf-acroform input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let font = request
            .blob("font")
            .map(|b| lattice_pack_sdk::read_all(host, b, 16000000))
            .transpose()?;
        let fields: std::collections::BTreeMap<_, _> = values
            .iter()
            .map(|(k, v, s)| (k.as_str(), (v.as_str(), s.as_str())))
            .collect();

        if fields.len() != values.len() {
            return Err(PackError::invalid("duplicate field"));
        }
        let mut formats = std::collections::BTreeMap::new();
        if let Some(map) = request.input["formats"].as_object() {
            for (k, v) in map {
                formats.insert(
                    k.as_str(),
                    match v.as_str() {
                        Some("email") => lib::Kind::Email,
                        Some("number") => lib::Kind::Number,
                        Some("text") => lib::Kind::Text,
                        _ => return Err(invalid()),
                    },
                );
            }
        }
        let bytes =
            lib::binary::propose_with_font(&document, &fields, &formats, flatten, font.as_deref())
                .map_err(|e| PackError::invalid(e.to_string()))?;
        Ok(Outcome::of(&json!({"result":values.len()}))?.with_file(
            "draft.pdf",
            "application/pdf",
            bytes,
        ))
    }
}
