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
        let fields = values
            .iter()
            .map(|(k, v, s)| (k.as_str(), (v.as_str(), s.as_str())))
            .collect();
        let bytes = lib::binary::propose_with_font(
            &document,
            &fields,
            &Default::default(),
            flatten,
            font.as_deref(),
        )
        .map_err(|_| invalid())?;
        Ok(Outcome::of(&json!({"result":values.len()}))?.with_file(
            "draft.pdf",
            "application/pdf",
            bytes,
        ))
    }
}
