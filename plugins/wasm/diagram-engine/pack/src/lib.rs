use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct DiagramEngine;

export_pack!(DiagramEngine);

use diagram_engine as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    source: String,
}
impl Pack for DiagramEngine {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let bad = || PackError::invalid("invalid diagram");
        if request.action == "graph" {
            let id = request.input["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(bad)?;
            let graph = host.graph_neighbors(id, &[], 100)?;
            let source = graph
                .edges
                .iter()
                .map(|e| format!("{} --> {}", e.source, e.target))
                .collect::<Vec<_>>()
                .join("\n");
            let g = lib::Graph::mermaid(&source).ok_or_else(bad)?;
            let mut out = Outcome::of(&json!({"result":g.layout()}))?;
            out.proposals.push(lattice_pack_sdk::Proposal {
                target: lattice_pack_sdk::ProposalTarget::Graph,
                format: "graph-mutation".into(),
                summary: "Update node positions".into(),
                patch: json!({"positions":g.layout()}),
                evidence: vec![],
            });
            return Ok(out);
        }
        if matches!(request.action.as_str(), "svg" | "drawing" | "mermaid") {
            let bytes = lattice_pack_sdk::read_all(
                host,
                request.blob("document").ok_or_else(bad)?,
                16000000,
            )?;
            let text = std::str::from_utf8(&bytes).map_err(|_| bad())?;
            let mut output = json!({"result":1});
            let mut render = || {
                let flow = lib::flow::Flow::parse(text).ok_or_else(bad)?;
                if !flow.warnings.is_empty() {
                    output["warnings"] = json!(flow.warnings);
                }
                Ok::<_, PackError>(flow.draw())
            };
            let (name, mime, data) = match request.action.as_str() {
                "svg" => ("diagram.svg", "image/svg+xml", render()?.1),
                "drawing" => (
                    "diagram.excalidraw",
                    "application/json",
                    render()?.0.to_string(),
                ),
                _ => (
                    "diagram.mmd",
                    "text/plain",
                    lib::flow::to_mermaid(&serde_json::from_str(text).map_err(|_| bad())?)
                        .ok_or_else(bad)?,
                ),
            };
            return Ok(Outcome::json(output).with_file(name, mime, data.into_bytes()));
        }

        if request.action != "layout" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { source } = input(request)?;
        let invalid = || PackError::invalid("invalid diagram-engine input");
        let flow = lib::flow::Flow::parse(&source).ok_or_else(invalid)?;
        let mut output = json!({"result":flow.layout()});
        if !flow.warnings.is_empty() {
            output["warnings"] = json!(flow.warnings);
        }
        Ok(Outcome::json(output))
    }
}
