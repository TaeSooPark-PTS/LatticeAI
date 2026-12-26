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
        if request.action == "structured" {
            #[derive(Deserialize)]
            struct Change {
                kind: String,
                target: String,
                value: String,
                condition: Option<String>,
                revision: u64,
            }
            let Change {
                kind,
                target,
                value,
                condition,
                revision,
            } = input(request)?;
            let invalid = || PackError::invalid("invalid structured change");
            let column = |s: &str| {
                (1..=3).contains(&s.len())
                    && s.bytes().all(|b| b.is_ascii_uppercase())
                    && audit(&format!("{s}1"))
            };
            let cell = |s: &str| {
                s.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                    && s.starts_with(|c: char| c.is_ascii_uppercase())
                    && s.ends_with(|c: char| c.is_ascii_digit())
                    && audit(s)
            };
            let valid = match kind.as_str() {
                "column" => {
                    column(&target)
                        && !value.trim().is_empty()
                        && !value.trim_start().starts_with(['=', '+', '-', '@'])
                }
                "formula" => cell(&target) && value.starts_with('=') && audit(&value),
                "conditional_format" => {
                    (column(&target)
                        || cell(&target)
                        || target
                            .split_once(':')
                            .is_some_and(|(a, b)| cell(a) && cell(b)))
                        && condition.as_deref().is_some_and(audit)
                        && !value.is_empty()
                        && value.chars().all(|c| c.is_alphanumeric() || c == '#')
                }
                _ => false,
            };
            if !valid || (kind != "conditional_format" && condition.is_some()) {
                return Err(invalid());
            }
            let mut patch = json!({"kind":kind,"target":target,"value":value,"revision":revision});
            if let Some(expr) = condition {
                patch["condition"] = json!(expr);
            }
            return proposal(request, revision, json!({"result":patch}), None);
        }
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
                let line = expand(s, &request.input["cells"]);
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
                None,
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
        let instruction = expand(&instruction, &request.input["cells"]);
        let p = lib::propose(&instruction, revision, audit).ok_or_else(invalid)?;
        proposal(
            request,
            revision,
            json!({"result":{"target":p.target,"value":p.value,"revision":p.revision}}),
            Some(format!("{:?}", p.change)),
        )
    }
}

fn expand(s: &str, cells: &serde_json::Value) -> String {
    if let Some(col) = s
        .trim()
        .strip_suffix("열에 합계 넣어줘")
        .filter(|c| (1..=3).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_uppercase()))
    {
        let mut rows = cells
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, v)| !v.is_null() && v.as_str() != Some(""))
            .filter_map(|(k, _)| k.strip_prefix(col)?.parse::<u32>().ok())
            .filter(|r| (1..=1048576).contains(r));
        if let Some(row) = rows.next() {
            let (first, last) = rows.fold((row, row), |(a, b), n| (a.min(n), b.max(n)));
            return format!("수식 {col}{} =SUM({col}{first}:{col}{last})", last + 1);
        }
        return String::new();
    }
    s.to_owned()
}
fn proposal(
    request: &Request,
    revision: u64,
    data: serde_json::Value,
    change: Option<String>,
) -> PackResult<Outcome> {
    let mut out = Outcome::json(data);
    if let Some(id) = request.input["document"].as_str() {
        let mut patch = out.output["result"].clone();
        if let Some(change) = change {
            patch["change"] = json!(change);
        }
        out.proposals.push(lattice_pack_sdk::Proposal {
            target: lattice_pack_sdk::ProposalTarget::Document {
                document_id: id.into(),
                base_revision: revision.to_string(),
            },
            format: "cell-patch".into(),
            patch,
            summary: "시트 변경 / Sheet changes".into(),
            evidence: vec![],
        })
    }
    Ok(out)
}
