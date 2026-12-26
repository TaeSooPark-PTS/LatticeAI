pub(super) mod docx;
pub(super) mod html;
pub(super) mod hwp;
pub(super) mod hwpx;
pub(super) mod pdf;
pub(super) mod pptx;
pub(super) mod xlsx;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::doc_ir::{DocIR, ParentCell, Table, TableError, TableParts, TableSource};

/// Why a table is missing from the parsed blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableIssueReason {
    /// The part that holds the table could not be read.
    Unreadable,
    /// The cells of a drawn table do not form rectangles.
    Shape,
    Invalid(TableError),
}

/// A table that was found but could not be represented.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableIssue {
    pub source: Option<TableSource>,
    pub reason: TableIssueReason,
}

/// A table under construction. `parent` names another draft of the same part.
pub(super) struct Draft {
    pub parts: TableParts,
    pub parent: Option<(usize, u32, u32)>,
}

impl Draft {
    pub fn new(source: TableSource) -> Self {
        Self {
            parts: TableParts::new(source, Vec::new()),
            parent: None,
        }
    }
}

#[derive(Default)]
pub(super) struct TableSink {
    tables: Vec<Table>,
    issues: Vec<TableIssue>,
}

impl TableSink {
    pub fn issue(&mut self, source: Option<TableSource>, reason: TableIssueReason) {
        self.issues.push(TableIssue { source, reason });
    }

    /// Adds drafts in document order, so a parent always comes before its nested tables.
    pub fn add(&mut self, drafts: Vec<Draft>) {
        let mut positions = HashMap::new();
        for (id, mut draft) in drafts.into_iter().enumerate() {
            draft.parts.source.parent = draft.parent.and_then(|(parent, row, col)| {
                Some(ParentCell {
                    table: *positions.get(&parent)?,
                    row,
                    col,
                })
            });
            let source = draft.parts.source.clone();
            match Table::new(draft.parts) {
                Ok(table) => {
                    positions.insert(id, self.tables.len());
                    self.tables.push(table);
                }
                Err(TableError::Empty) => {}
                Err(error) => self.issue(Some(source), TableIssueReason::Invalid(error)),
            }
        }
    }

    pub fn finish(self) -> (Vec<DocIR>, Vec<TableIssue>) {
        (
            self.tables.into_iter().map(DocIR::Table).collect(),
            self.issues,
        )
    }
}

/// Text of one cell, with one line per paragraph.
#[derive(Default)]
pub(super) struct CellText(String);

impl CellText {
    pub fn push(&mut self, text: &str) {
        self.0.push_str(text);
    }

    /// Separates words, unless the text already ends with white space.
    pub fn space(&mut self) {
        if !self.0.is_empty() && !self.0.ends_with(char::is_whitespace) {
            self.0.push(' ');
        }
    }

    pub fn end_paragraph(&mut self) {
        if !self.0.is_empty() && !self.0.ends_with('\n') {
            self.0.push('\n');
        }
    }

    pub fn finish(self) -> String {
        self.0.trim().to_string()
    }
}
