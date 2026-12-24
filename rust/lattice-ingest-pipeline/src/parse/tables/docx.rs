use std::collections::HashMap;

use quick_xml::events::BytesStart;

use super::super::ooxml::{attribute, visit, Xml};
use super::super::ParseError;
use super::{CellText, Draft, TableIssueReason, TableSink};
use crate::doc_ir::{Cell, TableFormat, TableNote, TableSource};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Merge {
    None,
    Restart,
    Continue,
}

struct OpenCell {
    span: u32,
    vertical: Merge,
    horizontal: Merge,
    text: CellText,
    nested: Vec<usize>,
}

struct OpenTable {
    id: usize,
    rows: u32,
    col: u32,
    header_row: bool,
    header_rows: u32,
    cells: Vec<Cell>,
    notes: Vec<TableNote>,
    merges: HashMap<u32, usize>,
    last: Option<usize>,
    cell: Option<OpenCell>,
}

impl OpenTable {
    fn new(id: usize) -> Self {
        Self {
            id,
            rows: 0,
            col: 0,
            header_row: false,
            header_rows: 0,
            cells: Vec::new(),
            notes: Vec::new(),
            merges: HashMap::new(),
            last: None,
            cell: None,
        }
    }

    fn row(&self) -> u32 {
        self.rows.saturating_sub(1)
    }

    fn start_row(&mut self) {
        self.rows = self.rows.saturating_add(1);
        self.col = 0;
        self.header_row = false;
        self.last = None;
    }

    fn end_row(&mut self) {
        if self.header_row && self.header_rows == self.row() {
            self.header_rows = self.rows;
        }
    }

    /// Index of the cell that a continued merge belongs to.
    fn continued(&self, cell: &OpenCell) -> Option<usize> {
        if cell.horizontal == Merge::Continue {
            return self.last;
        }
        let index = *self.merges.get(&self.col)?;
        let above = &self.cells[index];
        (above.col_span == cell.span && above.row.checked_add(above.row_span)? == self.row())
            .then_some(index)
    }

    fn end_cell(&mut self, drafts: &mut [Draft]) {
        let Some(open) = self.cell.take() else {
            return;
        };
        let (row, col) = (self.row(), self.col);
        let continues = open.vertical == Merge::Continue || open.horizontal == Merge::Continue;
        let target = if continues {
            self.continued(&open)
        } else {
            None
        };
        let text = open.text.finish();
        let index = match target {
            Some(index) => {
                let anchor = &mut self.cells[index];
                if open.horizontal == Merge::Continue {
                    anchor.col_span = anchor.col_span.saturating_add(open.span);
                } else {
                    anchor.row_span += 1;
                }
                if !text.is_empty() {
                    self.notes.push(TableNote::CoveredText { row, col, text });
                }
                index
            }
            None => {
                if continues {
                    self.notes.push(TableNote::BrokenMerge { row, col });
                }
                self.cells
                    .push(Cell::new(row, col, text).spanning(1, open.span));
                self.cells.len() - 1
            }
        };
        if open.vertical == Merge::None {
            self.merges.remove(&col);
        } else if open.horizontal != Merge::Continue {
            self.merges.insert(col, index);
        }
        let anchor = &self.cells[index];
        for nested in open.nested {
            drafts[nested].parent = Some((self.id, anchor.row, anchor.col));
        }
        self.last = Some(index);
        self.col = col.saturating_add(open.span);
    }
}

fn merge_value(tag: &BytesStart<'_>) -> Result<Merge, ParseError> {
    Ok(
        match attribute(tag, "w:val")?
            .or(attribute(tag, "val")?)
            .as_deref()
        {
            Some("restart") => Merge::Restart,
            _ => Merge::Continue,
        },
    )
}

fn number(tag: &BytesStart<'_>) -> Result<Option<u32>, ParseError> {
    Ok(attribute(tag, "w:val")?
        .or(attribute(tag, "val")?)
        .and_then(|value| value.trim().parse().ok()))
}

fn enabled(tag: &BytesStart<'_>) -> Result<bool, ParseError> {
    let value = attribute(tag, "w:val")?.or(attribute(tag, "val")?);
    Ok(!matches!(value.as_deref(), Some("0" | "false" | "off")))
}

/// Subtrees that hold tab stops, removed text, earlier formatting or a second copy of the content.
fn is_hidden(name: &str) -> bool {
    name.ends_with("Change") || matches!(name, "del" | "moveFrom" | "Fallback" | "tabs")
}

pub(in super::super) fn collect(xml: &[u8], sink: &mut TableSink) {
    let mut drafts: Vec<Draft> = Vec::new();
    let mut open: Vec<OpenTable> = Vec::new();
    let mut hidden = None;
    let mut text_depth = None;
    let result = visit(xml, "document", |event, depth| {
        if let Some(limit) = hidden {
            if matches!(event, Xml::End(_)) && depth == limit {
                hidden = None;
            }
            return Ok(());
        }
        match event {
            Xml::Start(tag) => {
                let name = tag.local_name();
                let name = name.as_ref();
                if is_hidden(name) {
                    hidden = Some(depth);
                    return Ok(());
                }
                if name == "tbl" {
                    let id = drafts.len();
                    drafts.push(Draft::new(TableSource::new(TableFormat::Docx)));
                    if let Some(cell) = open.last_mut().and_then(|table| table.cell.as_mut()) {
                        cell.nested.push(id);
                    }
                    open.push(OpenTable::new(id));
                    return Ok(());
                }
                let Some(table) = open.last_mut() else {
                    return Ok(());
                };
                match name {
                    "tr" => table.start_row(),
                    "gridBefore" => {
                        table.col = table.col.saturating_add(number(tag)?.unwrap_or(0));
                    }
                    "tblHeader" => table.header_row = enabled(tag)?,
                    "tc" => {
                        table.cell = Some(OpenCell {
                            span: 1,
                            vertical: Merge::None,
                            horizontal: Merge::None,
                            text: CellText::default(),
                            nested: Vec::new(),
                        });
                    }
                    "t" => text_depth = Some(depth),
                    _ => {
                        let Some(cell) = table.cell.as_mut() else {
                            return Ok(());
                        };
                        match name {
                            "gridSpan" => cell.span = number(tag)?.unwrap_or(1).max(1),
                            "vMerge" => cell.vertical = merge_value(tag)?,
                            "hMerge" => cell.horizontal = merge_value(tag)?,
                            "tab" => cell.text.push("\t"),
                            "br" | "cr" => cell.text.push("\n"),
                            "noBreakHyphen" => cell.text.push("-"),
                            _ => {}
                        }
                    }
                }
            }
            Xml::Text(text) if text_depth == Some(depth) => {
                if let Some(cell) = open.last_mut().and_then(|table| table.cell.as_mut()) {
                    cell.text.push(text);
                }
            }
            Xml::End(name) => {
                if text_depth == Some(depth) {
                    text_depth = None;
                }
                let Some(table) = open.last_mut() else {
                    return Ok(());
                };
                match name {
                    "p" => {
                        if let Some(cell) = table.cell.as_mut() {
                            cell.text.end_paragraph();
                        }
                    }
                    "tc" => table.end_cell(&mut drafts),
                    "tr" => table.end_row(),
                    "tbl" => {
                        if let Some(table) = open.pop() {
                            let parts = &mut drafts[table.id].parts;
                            parts.header_rows =
                                (table.header_rows > 0).then_some(table.header_rows);
                            parts.cells = table.cells;
                            parts.notes = table.notes;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    });
    if result.is_err() {
        let source = TableSource::new(TableFormat::Docx);
        sink.issue(Some(source), TableIssueReason::Unreadable);
        return;
    }
    sink.add(drafts);
}
