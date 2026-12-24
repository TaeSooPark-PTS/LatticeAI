//! Reads office documents for the agent and turns its edits of HWPX files into proposals.

use lattice_agent::tools::formats::{DocumentFormats, StagedEdit, TextEdit};
use lattice_agent::tools::native_readonly::DOCUMENT_MAX_READ_BYTES;
use lattice_agent::tools::safe_io::safe_read_bytes;
use lattice_agent::tools::sandbox::Workspace;
use lattice_auth::governance::proposals::MAX_DIFF_LINES;
use lattice_ingest_pipeline::doc_ir::{Cell, DocIR};
use lattice_ingest_pipeline::parse::{parse_document_bytes, ParsedDocument};
use lattice_ingest_pipeline::parts::audit_summary;
use lattice_ingest_pipeline::{BlockPatch, HwpxDocument, HwpxProposal};
use serde_json::{json, Map, Value};

/// The kind of a proposal that changes paragraphs of an HWPX file.
pub const HWPX_KIND: &str = "hwpx_update";

/// The formats of the ingest pipeline.
#[derive(Debug, Clone, Copy, Default)]
pub struct PipelineFormats;

fn is_hwpx(name: &str) -> bool {
    name.trim().to_ascii_lowercase().ends_with(".hwpx")
}

/// Most rows of merged tables that one answer repeats.
const MAX_MERGED_ROWS: usize = 60;

/// The tables whose merged cells plain text cannot show.
///
/// Every place that a merged cell covers holds its text, and every column has its full header
/// path. `more_rows` counts the rows that did not fit.
fn merged_tables(blocks: &[DocIR]) -> Vec<Value> {
    let mut left = MAX_MERGED_ROWS;
    let mut output = Vec::new();
    for (index, table) in blocks.iter().filter_map(DocIR::as_table).enumerate() {
        if left == 0 {
            break;
        }
        if !table.cells().iter().any(Cell::is_merged) {
            continue;
        }
        let rows: Vec<u32> = table
            .filled_rows()
            .iter()
            .copied()
            .filter(|row| *row >= table.header_rows())
            .collect();
        let shown = rows.len().min(left);
        left -= shown;
        let mut entry = Map::from_iter([
            ("table".into(), json!(index + 1)),
            ("columns".into(), json!(table.column_labels())),
            (
                "rows".into(),
                rows[..shown]
                    .iter()
                    .map(|row| json!(table.row(*row)))
                    .collect(),
            ),
        ]);
        if let Some(caption) = table.caption() {
            entry.insert("caption".into(), json!(caption));
        }
        if let Some(page) = table.source().page {
            entry.insert("page".into(), json!(page));
        }
        if shown < rows.len() {
            entry.insert("more_rows".into(), json!(rows.len() - shown));
        }
        output.push(Value::Object(entry));
    }
    output
}

fn answer(document: ParsedDocument, name: &str, bytes: &[u8]) -> Map<String, Value> {
    let ParsedDocument {
        mut fields,
        blocks,
        table_issues,
    } = document;
    let text = ["content", "preview"]
        .iter()
        .filter_map(|key| fields.get(*key).and_then(Value::as_str))
        .find(|text| !text.trim().is_empty())
        .unwrap_or_default()
        .to_owned();
    fields.retain(|key, value| {
        value.is_u64()
            && matches!(
                key.as_str(),
                "pages" | "paragraphs" | "sheets" | "slides" | "sections"
            )
    });
    fields.insert("chars".into(), json!(text.chars().count()));
    fields.insert("text".into(), json!(text));
    let tables = blocks.iter().filter(|block| block.as_table().is_some());
    fields.insert("table_count".into(), json!(tables.count()));
    let merged = merged_tables(&blocks);
    if !merged.is_empty() {
        fields.insert("merged_tables".into(), json!(merged));
    }
    if !table_issues.is_empty() {
        fields.insert("table_issues".into(), json!(table_issues));
    }
    if let Some(audit) = audit_summary(name, bytes) {
        fields.insert("sheet_audit".into(), audit);
    }
    fields
}

impl DocumentFormats for PipelineFormats {
    fn read(&self, name: &str, bytes: &[u8]) -> Option<Result<Map<String, Value>, String>> {
        match parse_document_bytes(name, bytes) {
            Ok(None) => None,
            Ok(Some(document)) => Some(Ok(answer(document, name, bytes))),
            Err(error) => Some(Err(error.to_string())),
        }
    }

    fn is_staged(&self, name: &str) -> bool {
        is_hwpx(name)
    }

    fn stage(&self, bytes: &[u8], edit: TextEdit<'_>) -> Result<StagedEdit, String> {
        let document = HwpxDocument::open(bytes).map_err(|error| error.to_string())?;
        let patches = patches(&document, edit)?;
        let proposal = document
            .propose(&patches)
            .map_err(|error| error.to_string())?;
        if proposal.changes.is_empty() {
            return Err("the new text is the same as the old one".into());
        }
        let mut payload = Map::new();
        payload.insert("base_exists".into(), json!(true));
        payload.insert("base_sha256".into(), json!(proposal.base_sha256));
        payload.insert(
            "change_sha256".into(),
            json!(proposal.sha256().map_err(|error| error.to_string())?),
        );
        payload.insert("notes".into(), json!(proposal.notes));
        payload.insert("change".into(), json!(proposal));
        Ok(StagedEdit {
            kind: HWPX_KIND,
            diff: diff(&proposal, edit.path),
            payload,
        })
    }
}

fn patches(document: &HwpxDocument, edit: TextEdit<'_>) -> Result<Vec<BlockPatch>, String> {
    if edit.old.is_empty() {
        return Err("old_string must hold the text to replace".into());
    }
    let found: usize = document
        .blocks()
        .iter()
        .map(|block| block.text.matches(edit.old).count())
        .sum();
    match found {
        0 => {
            return Err(
                "old_string was not found in one paragraph of the document. Use the exact text of a single paragraph".into(),
            )
        }
        2.. if !edit.all => {
            return Err(format!(
                "old_string was found {found} times. Use a longer text or replace_all=true"
            ))
        }
        _ => {}
    }
    Ok(document
        .blocks()
        .iter()
        .filter(|block| block.text.contains(edit.old))
        .map(|block| BlockPatch::ReplaceText {
            block: block.id.clone(),
            expected: block.text.clone(),
            text: block.text.replace(edit.old, edit.new),
        })
        .collect())
}

fn diff(proposal: &HwpxProposal, path: &str) -> Vec<String> {
    let mut lines = vec![format!("--- a/{path}"), format!("+++ b/{path}")];
    for change in &proposal.changes {
        lines.push(format!("@@ {} @@", change.block));
        for (mark, text) in [('-', &change.before), ('+', &change.after)] {
            let text = text.iter().flat_map(|text| text.split('\n'));
            lines.extend(text.map(|line| format!("{mark}{}", line.replace('\u{FFFC}', "▢"))));
        }
    }
    lines.truncate(MAX_DIFF_LINES);
    lines
}

/// Why a reviewed change was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotApplied {
    /// The file is no longer the one that was reviewed.
    Changed {
        current_sha256: String,
    },
    Missing,
    Invalid(String),
}

/// Writes exactly the reviewed change into the file.
pub fn apply(workspace: &Workspace, path: &str, payload: &Value) -> Result<(), NotApplied> {
    let invalid = |error: String| NotApplied::Invalid(error);
    let change: HwpxProposal = payload
        .get("change")
        .cloned()
        .and_then(|change| serde_json::from_value(change).ok())
        .ok_or_else(|| invalid("the proposal holds no document change".into()))?;
    let reviewed = payload.get("change_sha256").and_then(Value::as_str);
    if change.sha256().ok().as_deref() != reviewed {
        return Err(invalid("the stored change is not the reviewed one".into()));
    }
    let target = workspace
        .resolve(path)
        .map_err(|error| invalid(error.message))?;
    if !is_hwpx(path) || !target.is_file() {
        return Err(NotApplied::Missing);
    }
    let bytes = safe_read_bytes(workspace, &target, DOCUMENT_MAX_READ_BYTES)
        .map_err(|error| invalid(error.message))?;
    let document = HwpxDocument::open(&bytes).map_err(|error| invalid(error.to_string()))?;
    if document.sha256() != change.base_sha256 {
        return Err(NotApplied::Changed {
            current_sha256: document.sha256().to_owned(),
        });
    }
    let after = document
        .apply(&change)
        .map_err(|error| invalid(error.to_string()))?;
    lattice_auth::atomic::replace_bytes(&target, &after)
        .map_err(|error| invalid(format!("{path} could not be saved: {error}")))
}
