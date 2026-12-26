use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct TaxEvidence;

export_pack!(TaxEvidence);

use serde_json::json;
use tax_evidence as lib;
#[derive(Deserialize)]
struct Input {
    required: Vec<String>,
    evidence: String,
}
impl Pack for TaxEvidence {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action == "index" {
            #[derive(Deserialize)]
            struct Batch {
                required: Vec<String>,
                documents: Vec<String>,
            }
            let Batch {
                required,
                documents,
            } = input(request)?;
            let redact = request.input["redact"].as_bool().unwrap_or(true);
            let mut texts = vec![];
            let mut warnings = vec![];
            for (index, id) in documents.iter().enumerate() {
                let raw = host
                    .document_open(id, "text")
                    .and_then(|b| lattice_pack_sdk::read_all(host, &b, 16000000));
                if let Some(t) = raw
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
                    .filter(|s| !s.trim().is_empty() && !id.trim().is_empty())
                {
                    let original = if let Some(name) = request.input["originals"][id].as_str() {
                        let mut matches = request
                            .blobs
                            .iter()
                            .filter(|b| b.slot == "original" && b.name == name);
                        let file = matches.next().cloned();
                        file.filter(|_| matches.next().is_none())
                            .ok_or_else(|| PackError::invalid("missing or ambiguous original"))
                    } else {
                        host.document_open(id, "original")
                    };
                    match original.and_then(|b| {
                        lattice_pack_sdk::read_all(host, &b, 16000000).map(|bytes| (bytes, b.name))
                    }) {
                        Ok((bytes, name)) if !bytes.is_empty() => texts.push((id, t, bytes, name)),
                        _ => warnings.push(json!({"index":index,"reason":"missing original"})),
                    }
                } else {
                    warnings.push(json!({"index":index,"reason":"missing or invalid text"}))
                }
            }
            let docs = texts
                .iter()
                .map(|(id, t, bytes, _)| lib::Document {
                    bytes,
                    text: t,
                    evidence: id,
                })
                .collect::<Vec<_>>();
            if documents.is_empty() {
                return Err(PackError::invalid("missing evidence"));
            }
            let keys = required.iter().map(String::as_str).collect::<Vec<_>>();
            let packet = lib::prepare(&docs, &keys, redact)
                .ok_or_else(|| PackError::invalid("invalid evidence"))?;
            let hex =
                |bytes: [u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
            let mut result = json!({"missing":packet.missing});
            if redact {
                result["redacted_index"] = json!(packet
                    .redacted_index()
                    .into_iter()
                    .map(|(category, hash, id)| (category, hex(hash), hex(id)))
                    .collect::<Vec<_>>());
            } else {
                result["index"]=json!(packet.index.iter().zip(&texts).map(|(item,(_,_,_,name))|json!({"category":item.category,"hash":hex(item.hash),"filename":name,"evidence":item.evidence})).collect::<Vec<_>>());
            }
            let out = Outcome::json(json!({"result":result,"warnings":warnings}));
            let data = serde_json::to_vec_pretty(&out.output)
                .map_err(|_| PackError::invalid("index encoding"))?;
            return Ok(out.with_file("tax-index.json", "application/json", data));
        }

        if request.action != "classify" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { required, evidence } = input(request)?;
        let invalid = || PackError::invalid("invalid tax-evidence input");
        let document = lattice_pack_sdk::read_all(
            host,
            request.blob("document").ok_or_else(invalid)?,
            16000000,
        )?;
        let document = std::str::from_utf8(&document).map_err(|_| invalid())?;
        let keys = required.iter().map(String::as_str).collect::<Vec<_>>();
        let docs = [lib::Document {
            bytes: document.as_bytes(),
            text: document,
            evidence: &evidence,
        }];
        let p = lib::prepare(&docs, &keys, true).ok_or_else(invalid)?;
        Outcome::of(
            &json!({"result":{"category":p.index.first().ok_or_else(invalid)?.category,"missing":p.missing}}),
        )
    }
}
