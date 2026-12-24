mod audit;
use audit::audit;
use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct SheetCoauthor;

export_pack!(SheetCoauthor);

use serde_json::json;
use sheet_coauthor as lib;
#[derive(Deserialize)]
struct Input {
    instruction: String,
    revision: u64,
}
impl Pack for SheetCoauthor {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action == "batch" {
            #[derive(Deserialize)]
            struct Batch {
                revision: u64,
                instructions: Vec<String>,
            }
            let Batch {
                revision,
                instructions,
            } = input(request)?;
            let mut seen = std::collections::BTreeSet::new();
            let mut result = vec![];
            let mut warnings = vec![];
            for (index, s) in instructions.iter().enumerate() {
                let line = expand(s);
                if let Some(p) = lib::propose(&line, revision, audit)
                    .filter(|p| seen.insert(p.target.to_ascii_uppercase()))
                {
                    result.push(json!({"target":p.target,"value":p.value,"change":format!("{:?}",p.change),"revision":revision}));
                } else {
                    warnings
                        .push(json!({"index":index,"reason":"invalid, duplicate or unsafe change"}))
                }
            }
            if result.is_empty() {
                return Err(PackError::invalid("no valid changes"));
            }
            return proposal(
                request,
                revision,
                json!({"result":result,"warnings":warnings}),
            );
        }

        if request.action != "draft" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input {
            instruction,
            revision,
        } = input(request)?;
        let invalid = || PackError::invalid("invalid sheet-coauthor input");
        let instruction = expand(&instruction);
        let p = lib::propose(&instruction, revision, audit).ok_or_else(invalid)?;
        proposal(
            request,
            revision,
            json!({"result":{"target":p.target,"value":p.value,"revision":p.revision}}),
        )
    }
}

fn expand(s: &str) -> String {
    if let Some(col) = s
        .trim()
        .strip_suffix("열에 합계 넣어줘")
        .filter(|c| c.len() == 1 && c.bytes().all(|b| b.is_ascii_uppercase()))
    {
        return format!("수식 {col}101 =SUM({col}1:{col}100)");
    }
    s.to_owned()
}
fn proposal(request: &Request, revision: u64, data: serde_json::Value) -> PackResult<Outcome> {
    let mut out = Outcome::json(data);
    if let Some(id) = request.input["document"].as_str() {
        out.proposals.push(lattice_pack_sdk::Proposal {
            target: lattice_pack_sdk::ProposalTarget::Document {
                document_id: id.into(),
                base_revision: revision.to_string(),
            },
            format: "cell-patch".into(),
            patch: out.output["result"].clone(),
            summary: "시트 변경 / Sheet changes".into(),
            evidence: vec![],
        })
    }
    Ok(out)
}
