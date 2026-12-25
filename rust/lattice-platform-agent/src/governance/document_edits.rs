//! Reads office documents for the agent and turns its edits of HWPX and Word files into proposals.

mod word;

use lattice_agent::tools::formats::{DocumentFormats, StagedEdit, TextEdit};
use lattice_agent::tools::native_readonly::DOCUMENT_MAX_READ_BYTES;
use lattice_agent::tools::safe_io::safe_read_bytes;
use lattice_agent::tools::sandbox::Workspace;
use lattice_auth::governance::proposals::MAX_DIFF_LINES;
use lattice_base::pytime::{iso_seconds_for, unix_secs_now};
use lattice_ingest_pipeline::doc_ir::{Cell, DocIR};
use lattice_ingest_pipeline::parse::{
    hwpx_document::EditError, parse_document_bytes, ParseError, ParsedDocument,
};
use lattice_ingest_pipeline::parts::audit_summary;
use lattice_ingest_pipeline::{BlockPatch, DocxDocument, DocxProposal, HwpxDocument, HwpxProposal};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};

/// The kind of a proposal that changes paragraphs of an HWPX file.
pub const HWPX_KIND: &str = "hwpx_update";
/// The kind of a proposal that puts tracked changes into a Word document.
pub const DOCX_KIND: &str = "docx_update";

/// The formats of the ingest pipeline.
#[derive(Debug, Clone, Copy, Default)]
pub struct PipelineFormats;

fn has_extension(name: &str, extension: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    name.strip_suffix(extension)
        .is_some_and(|stem| stem.ends_with('.'))
}

/// A document format whose changes are reviewed before they are written.
trait Reviewed: Sized {
    type Change: Serialize + DeserializeOwned;
    const EXTENSION: &'static str;

    fn open(bytes: &[u8]) -> Result<Self, ParseError>;
    fn sha256(&self) -> &str;
    fn apply(&self, change: &Self::Change) -> Result<Vec<u8>, EditError>;
    fn base(change: &Self::Change) -> &str;
    fn digest(change: &Self::Change) -> Result<String, serde_json::Error>;
}

macro_rules! reviewed {
    ($document:ty, $change:ty, $extension:literal) => {
        impl Reviewed for $document {
            type Change = $change;
            const EXTENSION: &'static str = $extension;

            fn open(bytes: &[u8]) -> Result<Self, ParseError> {
                <$document>::open(bytes)
            }
            fn sha256(&self) -> &str {
                <$document>::sha256(self)
            }
            fn apply(&self, change: &Self::Change) -> Result<Vec<u8>, EditError> {
                <$document>::apply(self, change)
            }
            fn base(change: &Self::Change) -> &str {
                &change.base_sha256
            }
            fn digest(change: &Self::Change) -> Result<String, serde_json::Error> {
                change.sha256()
            }
        }
    };
}

reviewed!(HwpxDocument, HwpxProposal, "hwpx");
reviewed!(DocxDocument, DocxProposal, "docx");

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
        has_extension(name, HwpxDocument::EXTENSION) || has_extension(name, DocxDocument::EXTENSION)
    }

    fn stage(&self, bytes: &[u8], edit: TextEdit<'_>) -> Result<StagedEdit, String> {
        if has_extension(edit.path, DocxDocument::EXTENSION) {
            stage_word(bytes, edit)
        } else {
            stage_hwpx(bytes, edit)
        }
    }
}

const NO_CHANGE: &str = "the new text is the same as the old one";

fn staged<D: Reviewed>(
    kind: &'static str,
    diff: Vec<String>,
    change: &D::Change,
) -> Result<StagedEdit, String> {
    let digest = D::digest(change).map_err(|error| error.to_string())?;
    let payload = Map::from_iter([
        ("base_exists".into(), json!(true)),
        ("base_sha256".into(), json!(D::base(change))),
        ("change_sha256".into(), json!(digest)),
        ("change".into(), json!(change)),
    ]);
    Ok(StagedEdit {
        kind,
        diff,
        payload,
    })
}

fn stage_hwpx(bytes: &[u8], edit: TextEdit<'_>) -> Result<StagedEdit, String> {
    let document = HwpxDocument::open(bytes).map_err(|error| error.to_string())?;
    let proposal = document
        .propose(&patches(&document, edit)?)
        .map_err(|error| error.to_string())?;
    if proposal.changes.is_empty() {
        return Err(NO_CHANGE.into());
    }
    let changes = proposal
        .changes
        .iter()
        .map(|change| (&change.block, &change.before, &change.after));
    let mut edit = staged::<HwpxDocument>(HWPX_KIND, diff(changes, edit.path), &proposal)?;
    edit.payload.insert("notes".into(), json!(proposal.notes));
    Ok(edit)
}

fn stage_word(bytes: &[u8], edit: TextEdit<'_>) -> Result<StagedEdit, String> {
    let document = DocxDocument::open(bytes).map_err(|error| error.to_string())?;
    let at = format!("{}Z", iso_seconds_for(unix_secs_now()));
    let proposal = document
        .propose(&word::patches(&document, edit)?, &at)
        .map_err(|error| error.to_string())?;
    if proposal.changes.is_empty() {
        return Err(NO_CHANGE.into());
    }
    let changes = proposal
        .changes
        .iter()
        .map(|change| (&change.block, &change.before, &change.after));
    staged::<DocxDocument>(DOCX_KIND, diff(changes, edit.path), &proposal)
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

fn diff<'a>(
    changes: impl Iterator<Item = (&'a String, &'a Option<String>, &'a Option<String>)>,
    path: &str,
) -> Vec<String> {
    let mut lines = vec![format!("--- a/{path}"), format!("+++ b/{path}")];
    for (block, before, after) in changes {
        lines.push(format!("@@ {block} @@"));
        for (mark, text) in [('-', before), ('+', after)] {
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

/// Whether a proposal of this kind holds a change of a document.
pub fn is_document_kind(kind: &str) -> bool {
    [HWPX_KIND, DOCX_KIND].contains(&kind)
}

/// Writes exactly the reviewed change into the file.
pub fn apply(
    workspace: &Workspace,
    path: &str,
    kind: &str,
    payload: &Value,
) -> Result<(), NotApplied> {
    if kind == DOCX_KIND {
        apply_to::<DocxDocument>(workspace, path, payload)
    } else {
        apply_to::<HwpxDocument>(workspace, path, payload)
    }
}

fn apply_to<D: Reviewed>(
    workspace: &Workspace,
    path: &str,
    payload: &Value,
) -> Result<(), NotApplied> {
    let invalid = |error: String| NotApplied::Invalid(error);
    let change: D::Change = payload
        .get("change")
        .cloned()
        .and_then(|change| serde_json::from_value(change).ok())
        .ok_or_else(|| invalid("the proposal holds no document change".into()))?;
    let reviewed = payload.get("change_sha256").and_then(Value::as_str);
    if D::digest(&change).ok().as_deref() != reviewed {
        return Err(invalid("the stored change is not the reviewed one".into()));
    }
    let target = workspace
        .resolve(path)
        .map_err(|error| invalid(error.message))?;
    if !has_extension(path, D::EXTENSION) || !target.is_file() {
        return Err(NotApplied::Missing);
    }
    let bytes = safe_read_bytes(workspace, &target, DOCUMENT_MAX_READ_BYTES)
        .map_err(|error| invalid(error.message))?;
    let document = D::open(&bytes).map_err(|error| invalid(error.to_string()))?;
    if document.sha256() != D::base(&change) {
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
