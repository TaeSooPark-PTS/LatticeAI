use lattice_base::runtime::sha256_text;
use lattice_knowledge::graph_write::types::StructureChild;
use serde_json::{json, Map, Value};

use super::cases::court_cases;
use super::markers::squeeze;
use super::notes::{bibliography, footnotes};
use super::outline::StatuteOutline;
use super::references::references;

fn child(kind: &str, fields: Value) -> StructureChild {
    let payload = match fields {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    StructureChild {
        kind: kind.into(),
        payload,
        topics: Vec::new(),
    }
}

/// Describes the hierarchy, cases, footnotes and reference list of `text` as
/// children for the knowledge graph.
///
/// `parent` counts within the returned `legal_clause` nodes. `text_hash` covers
/// the clause without its children, so two revisions can be compared clause by
/// clause. Offsets are UTF-8 bytes.
pub fn structure_children(text: &str) -> Vec<StructureChild> {
    let outline = StatuteOutline::parse(text);
    let mut children: Vec<StructureChild> = outline
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let body = squeeze(&text[node.own.clone()]);
            child(
                "legal_clause",
                json!({
                    "index": index,
                    "parent": node.parent,
                    "level": node.kind.as_str(),
                    "citation": node.citation,
                    "title": node.title,
                    "start": node.span.start,
                    "end": node.span.end,
                    "deleted": node.deleted,
                    "citable": outline.is_citable(index),
                    "text_hash": sha256_text(&body),
                }),
            )
        })
        .collect();
    if !outline.is_empty() {
        children.extend(references(text, &outline).iter().map(|found| {
            child(
                "clause_reference",
                json!({
                    "law": found.law,
                    "citation": found.path.to_string(),
                    "start": found.span.start,
                    "end": found.span.end,
                }),
            )
        }));
    }
    children.extend(court_cases(text).iter().map(|case| {
        child(
            "court_case",
            json!({
                "number": case.number,
                "court": case.court,
                "decided": case.decided.map(|(y, m, d)| format!("{y:04}-{m:02}-{d:02}")),
                "disposition": case.disposition,
                "start": case.span.start,
                "end": case.span.end,
            }),
        )
    }));
    children.extend(footnotes(text).iter().map(|note| {
        child(
            "footnote",
            json!({
                "number": note.number,
                "text": squeeze(&text[note.body.clone()]),
                "mark": note.mark.start,
                "start": note.body.start,
                "end": note.body.end,
            }),
        )
    }));
    children.extend(bibliography(text).iter().map(|entry| {
        child(
            "bibliography_entry",
            json!({
                "label": entry.label,
                "group": entry.group,
                "text": entry.text,
                "start": entry.span.start,
                "end": entry.span.end,
            }),
        )
    }));
    children
}
