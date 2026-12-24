//! What a document holds besides its text: formulas, clauses, cited cases and the audit of its
//! sheets.
//!
//! Every way a document reaches the graph reads its parts here, so an upload, a note and a
//! watched folder store the same nodes.

use std::collections::{BTreeMap, BTreeSet};

use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::{ClauseRevision, GraphWriter};
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use serde_json::{json, Map, Value};

use crate::doc_ir::DocIR;
use crate::korean_structure::{references, structure_children, ClauseKind, StatuteOutline};
use crate::math::{extract_math, symbols, Markup, Math};
use crate::sections::{commit_overlay, OverlayScope};
use crate::sheet_audit::{audit_spreadsheet, Severity};

/// The most nodes of one kind that one document adds. The document keeps the full counts.
pub const MAX_NODES_PER_KIND: usize = 5_000;
/// The most findings of a sheet audit that are kept with a document.
pub const MAX_KEPT_FINDINGS: usize = 200;
const TITLE_CHARS: usize = 160;
const SUMMARY_CHARS: usize = 800;

#[derive(Debug, Clone, Default)]
pub struct DocumentParts {
    pub formulas: Vec<Math>,
    /// The audit of a workbook as it is kept with the document.
    pub sheet_audit: Option<Value>,
}

/// What [`store`] wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredParts {
    pub formulas: usize,
    pub clauses: usize,
    pub court_cases: usize,
    pub footnotes: usize,
    pub bibliography: usize,
    pub revision: ClauseRevision,
}

impl StoredParts {
    pub fn total(&self) -> usize {
        self.formulas + self.clauses + self.court_cases + self.footnotes + self.bibliography
    }

    /// The counts for a receipt, or nothing for a plain document.
    pub fn as_json(&self) -> Option<Value> {
        (self.total() > 0).then(|| {
            json!({
                "formulas": self.formulas,
                "clauses": self.clauses,
                "court_cases": self.court_cases,
                "footnotes": self.footnotes,
                "bibliography": self.bibliography,
                "revision": {
                    "unchanged": self.revision.unchanged,
                    "amended": self.revision.amended,
                    "added": self.revision.added,
                    "removed": self.revision.removed,
                    "uncertain": self.revision.uncertain,
                },
            })
        })
    }
}

fn markup(filename: &str) -> Option<Markup> {
    match lattice_base::pystr::py_suffix(filename)
        .to_ascii_lowercase()
        .as_str()
    {
        ".md" | ".markdown" => Some(Markup::Markdown),
        ".tex" | ".latex" => Some(Markup::Tex),
        _ => None,
    }
}

fn is_workbook(filename: &str) -> bool {
    matches!(
        lattice_base::pystr::py_suffix(filename)
            .to_ascii_lowercase()
            .as_str(),
        ".xlsx" | ".xlsm" | ".ods"
    )
}

/// Audits a workbook and keeps the counts of all findings with the first of them.
///
/// A workbook that cannot be read is reported as `unread`, never as clean.
pub fn audit_summary(filename: &str, bytes: &[u8]) -> Option<Value> {
    if !is_workbook(filename) {
        return None;
    }
    let report = match audit_spreadsheet(filename, bytes) {
        Ok(Some(report)) => report,
        Ok(None) => return None,
        Err(error) => return Some(json!({"status": "unread", "reason": error.to_string()})),
    };
    let count = |severity| {
        report
            .findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    };
    let mut kept: Vec<_> = report.findings.iter().collect();
    kept.sort_by_key(|finding| std::cmp::Reverse(finding.severity));
    kept.truncate(MAX_KEPT_FINDINGS);
    Some(json!({
        "status": "audited",
        "sheets": report.sheets,
        "formulas": report.formulas,
        "errors": count(Severity::Error),
        "warnings": count(Severity::Warning),
        "infos": count(Severity::Info),
        "macro_parts": report.macro_parts,
        "findings": kept,
        "findings_total": report.findings.len(),
        "notes": report.notes.iter().take(MAX_KEPT_FINDINGS).collect::<Vec<_>>(),
        "notes_total": report.notes.len(),
    }))
}

impl DocumentParts {
    /// Reads the parts that the text of a document no longer shows.
    pub fn read(filename: &str, bytes: &[u8], text: &str, blocks: &[DocIR]) -> Self {
        let mut formulas: Vec<Math> = blocks.iter().filter_map(DocIR::as_math).cloned().collect();
        if let Some(markup) = markup(filename) {
            formulas.extend(extract_math(text, markup));
        }
        Self {
            formulas,
            sheet_audit: audit_summary(filename, bytes),
        }
    }
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_string();
    }
    text.chars()
        .take(chars.saturating_sub(1))
        .chain(std::iter::once('…'))
        .collect()
}

struct Overlay<'a> {
    document_id: &'a str,
    scope: OverlayScope<'a>,
    nodes: Vec<NodeSpec>,
    edges: Vec<EdgeSpec>,
}

impl Overlay<'_> {
    fn id(&self, kind: &str, key: &str) -> String {
        let scope = self
            .scope
            .workspace_id
            .filter(|id| !id.is_empty())
            .unwrap_or("legacy-global");
        let digest = sha256_text(&format!("{scope}|{}|{kind}|{key}", self.document_id));
        format!("{kind}:{}", &digest[..24])
    }

    fn node(&mut self, id: &str, node_type: &str, title: &str, summary: &str, fields: Value) {
        let mut metadata = match fields {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        metadata.insert("source_node".into(), json!(self.document_id));
        metadata.insert("auto_extracted".into(), json!(true));
        metadata.insert("workspace_id".into(), json!(self.scope.workspace_id));
        self.nodes.push(self.scope.node(
            id.to_string(),
            node_type,
            cut(title, TITLE_CHARS),
            cut(summary, SUMMARY_CHARS),
            metadata,
        ));
    }

    fn edge(&mut self, from: &str, to: &str, edge_type: &str) {
        self.edges.push(EdgeSpec {
            from_node: from.to_string(),
            to_node: to.to_string(),
            edge_type: edge_type.to_string(),
            weight: 1.0,
            metadata: Map::new(),
            legacy_label: None,
        });
    }

    fn formulas(&mut self, formulas: &[Math]) -> usize {
        for (index, math) in formulas.iter().enumerate().take(MAX_NODES_PER_KIND) {
            let shown = if math.latex.is_empty() {
                &math.source
            } else {
                &math.latex
            };
            let id = self.id("formula", &format!("{index}|{shown}"));
            let meanings = math
                .meanings
                .iter()
                .map(|meaning| format!("{}: {}", meaning.symbol, meaning.meaning))
                .collect::<Vec<_>>()
                .join(", ");
            self.node(
                &id,
                "Formula",
                math.label.as_deref().unwrap_or(shown),
                &meanings,
                json!({
                    "index": index,
                    "format": math.format,
                    "display": math.display,
                    "latex": math.latex,
                    "source": math.source,
                    "label": math.label,
                    "place": math.place,
                    "symbols": symbols(&math.tree),
                    "meanings": math.meanings,
                    "notes": math.notes,
                }),
            );
            let document = self.document_id;
            self.edge(&id, document, "part_of");
        }
        formulas.len()
    }

    fn clauses(&mut self, title: &str, text: &str) -> usize {
        let outline = StatuteOutline::parse(text);
        if !outline
            .nodes
            .iter()
            .any(|node| node.kind == ClauseKind::Article)
        {
            return 0;
        }
        let ids: Vec<String> = outline
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| self.id("clause", &format!("{index}|{}", node.citation)))
            .collect();
        let mut mentions: BTreeMap<usize, Vec<Value>> = BTreeMap::new();
        for found in references(text, &outline) {
            let Some(inside) = outline.enclosing(&found.span) else {
                continue;
            };
            let target = match (&found.law, outline.resolve(&found.path)) {
                (None, crate::korean_structure::Resolution::Found(target)) => Some(target),
                _ => None,
            };
            if let Some(target) = target.filter(|target| *target != inside) {
                if inside < MAX_NODES_PER_KIND && target < MAX_NODES_PER_KIND {
                    self.edge(&ids[inside], &ids[target], "references");
                }
            }
            mentions.entry(inside).or_default().push(json!({
                "law": found.law,
                "citation": found.path.to_string(),
                "clause": target.map(|target| ids[target].clone()),
            }));
        }
        for (index, node) in outline.nodes.iter().enumerate().take(MAX_NODES_PER_KIND) {
            let own = squeezed(&text[node.own.clone()]);
            let name = match &node.title {
                Some(heading) => format!("{} ({heading})", node.citation),
                None => node.citation.clone(),
            };
            self.node(
                &ids[index],
                "LegalClause",
                &format!("{title} {name}"),
                &own,
                json!({
                    "index": index,
                    "law": title,
                    "level": node.kind.as_str(),
                    "citation": node.citation,
                    "heading": node.title,
                    "text": own,
                    "text_hash": sha256_text(&own),
                    "deleted": node.deleted,
                    "citable": outline.is_citable(index),
                    "start": node.span.start,
                    "end": node.span.end,
                    "references": mentions.remove(&index).unwrap_or_default(),
                }),
            );
            let document = self.document_id;
            let parent = node.parent.map_or(document, |parent| ids[parent].as_str());
            self.edge(&ids[index], parent, "part_of");
        }
        outline.nodes.len()
    }

    /// Court cases, footnotes and entries of a reference list.
    fn citations(&mut self, text: &str) -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        let mut cases = BTreeSet::new();
        for child in structure_children(text) {
            let field = |key: &str| {
                child
                    .payload
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let number = child.payload.get("number").and_then(Value::as_u64);
            let (kind, node_type, edge_type, title, summary) = match child.kind.as_str() {
                "court_case" => {
                    let about = [field("court"), field("decided"), field("disposition")]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    (
                        "court_case",
                        "CourtCase",
                        "references",
                        field("number"),
                        about,
                    )
                }
                "footnote" => {
                    let title = number.map_or_else(String::new, |number| format!("[{number}]"));
                    ("footnote", "Footnote", "part_of", title, field("text"))
                }
                "bibliography_entry" => (
                    "bibliography_entry",
                    "BibliographyEntry",
                    "references",
                    field("text"),
                    field("text"),
                ),
                _ => continue,
            };
            if kind == "court_case" && !cases.insert(title.clone()) {
                continue;
            }
            let count = counts.entry(kind).or_insert(0);
            *count += 1;
            if *count > MAX_NODES_PER_KIND {
                continue;
            }
            let key = match kind {
                "court_case" => title.clone(),
                _ => format!("{count}|{title}"),
            };
            let id = self.id(kind, &key);
            self.node(
                &id,
                node_type,
                &title,
                &summary,
                Value::Object(child.payload),
            );
            let document = self.document_id;
            if edge_type == "part_of" {
                self.edge(&id, document, edge_type);
            } else {
                self.edge(document, &id, edge_type);
            }
        }
        counts
    }
}

/// Stores the parts of a document and compares its clauses with the revision it replaced.
pub fn store(
    writer: &GraphWriter,
    document_id: &str,
    title: &str,
    text: &str,
    parts: &DocumentParts,
    scope: OverlayScope<'_>,
) -> Result<StoredParts, CoreError> {
    if document_id.is_empty() {
        return Ok(StoredParts::default());
    }
    let mut overlay = Overlay {
        document_id,
        scope,
        nodes: Vec::new(),
        edges: Vec::new(),
    };
    let law = title
        .rsplit_once('.')
        .map_or(title, |(stem, _)| stem)
        .trim();
    let formulas = overlay.formulas(&parts.formulas);
    let clauses = overlay.clauses(law, text);
    let counts = overlay.citations(text);
    let count = |kind: &str| counts.get(kind).copied().unwrap_or(0);
    let mut stored = StoredParts {
        formulas,
        clauses,
        court_cases: count("court_case"),
        footnotes: count("footnote"),
        bibliography: count("bibliography_entry"),
        revision: ClauseRevision::default(),
    };
    if stored.total() > 0 {
        commit_overlay(writer, overlay.nodes, overlay.edges)?;
    }
    stored.revision = writer.link_part_revision(document_id)?;
    Ok(stored)
}

#[cfg(test)]
mod tests;
