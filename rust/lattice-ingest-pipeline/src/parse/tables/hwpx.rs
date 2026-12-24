use std::collections::HashSet;

use quick_xml::events::BytesStart;

use super::super::ooxml::{attribute, visit, Xml};
use super::super::ParseError;
use super::{CellText, Draft, TableIssueReason, TableSink};
use crate::doc_ir::{Cell, TableError, TableFormat, TableSource, MAX_COVERED_SLOTS};

#[derive(Default)]
struct OpenCell {
    address: (Option<u32>, Option<u32>),
    span: (u32, u32),
    header: bool,
    text: CellText,
    nested: Vec<usize>,
}

#[derive(Default)]
struct OpenTable {
    id: usize,
    rows: u32,
    col: u32,
    cells: Vec<Cell>,
    taken: HashSet<(u32, u32)>,
    too_large: bool,
    cell: Option<OpenCell>,
    caption: Option<CellText>,
}

impl OpenTable {
    fn end_cell(&mut self, drafts: &mut [Draft]) {
        let Some(open) = self.cell.take() else {
            return;
        };
        let row = open.address.0.unwrap_or(self.rows.saturating_sub(1));
        let col = open.address.1.unwrap_or_else(|| {
            let mut col = self.col;
            while self.taken.contains(&(row, col)) {
                col += 1;
            }
            col
        });
        let (row_span, col_span) = open.span;
        let area = u64::from(row_span) * u64::from(col_span);
        if self.taken.len() as u64 + area > MAX_COVERED_SLOTS as u64 {
            self.too_large = true;
            return;
        }
        if row_span > 1 {
            for lower in 1..row_span {
                for right in 0..col_span {
                    self.taken
                        .insert((row.saturating_add(lower), col.saturating_add(right)));
                }
            }
        }
        self.col = col.saturating_add(col_span);
        for nested in open.nested {
            drafts[nested].parent = Some((self.id, row, col));
        }
        let mut cell = Cell::new(row, col, open.text.finish()).spanning(row_span, col_span);
        cell.header = open.header;
        self.cells.push(cell);
    }

    /// Leading rows in which every cell is marked as a header.
    fn header_rows(&self) -> Option<u32> {
        let first_data = self
            .cells
            .iter()
            .filter(|cell| !cell.header)
            .map(|cell| cell.row)
            .min();
        let rows = match first_data {
            Some(row) => row,
            None => self.cells.iter().map(|cell| cell.row + 1).max()?,
        };
        (rows > 0).then_some(rows)
    }
}

fn number(tag: &BytesStart<'_>, name: &str) -> Result<Option<u32>, ParseError> {
    Ok(attribute(tag, name)?.and_then(|value| value.trim().parse().ok()))
}

pub(in super::super) fn collect(xml: &[u8], section: u32, sink: &mut TableSink) {
    let source = TableSource {
        section: Some(section),
        ..TableSource::new(TableFormat::Hwpx)
    };
    let mut drafts: Vec<Draft> = Vec::new();
    let mut open: Vec<OpenTable> = Vec::new();
    let mut text_depth: Option<usize> = None;
    let result = visit(xml, "sec", |event, depth| {
        match event {
            Xml::Start(tag) => {
                let name = tag.local_name();
                let name = name.as_ref();
                if name == "tbl" {
                    let id = drafts.len();
                    drafts.push(Draft::new(source.clone()));
                    if let Some(cell) = open.last_mut().and_then(|table| table.cell.as_mut()) {
                        cell.nested.push(id);
                    }
                    open.push(OpenTable {
                        id,
                        ..OpenTable::default()
                    });
                    return Ok(());
                }
                if name == "t" && text_depth.is_none() {
                    text_depth = Some(depth);
                }
                let Some(table) = open.last_mut() else {
                    return Ok(());
                };
                match name {
                    "tr" => {
                        table.rows = table.rows.saturating_add(1);
                        table.col = 0;
                    }
                    "tc" => {
                        table.cell = Some(OpenCell {
                            span: (1, 1),
                            header: matches!(
                                attribute(tag, "header")?.as_deref(),
                                Some("1" | "true")
                            ),
                            ..OpenCell::default()
                        });
                    }
                    "caption" if table.cell.is_none() => {
                        table.caption = Some(CellText::default());
                    }
                    _ => {
                        if let Some(cell) = table.cell.as_mut() {
                            match name {
                                "cellAddr" => {
                                    cell.address =
                                        (number(tag, "rowAddr")?, number(tag, "colAddr")?);
                                }
                                "cellSpan" => {
                                    cell.span = (
                                        number(tag, "rowSpan")?.unwrap_or(1).max(1),
                                        number(tag, "colSpan")?.unwrap_or(1).max(1),
                                    );
                                }
                                _ => {}
                            }
                        }
                        let mark = match name {
                            "lineBreak" => "\n",
                            "tab" => "\t",
                            _ => return Ok(()),
                        };
                        push(table, mark, text_depth.is_some());
                    }
                }
            }
            Xml::Text(text) if text_depth.is_some() => {
                if let Some(table) = open.last_mut() {
                    push(table, text, true);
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
                        if let Some(text) = target(table) {
                            text.end_paragraph();
                        }
                    }
                    "tc" => table.end_cell(&mut drafts),
                    "caption" if table.cell.is_none() => {
                        if let Some(caption) = table.caption.take() {
                            drafts[table.id].parts.caption =
                                Some(caption.finish()).filter(|text| !text.is_empty());
                        }
                    }
                    "tbl" => {
                        if let Some(table) = open.pop() {
                            if table.too_large {
                                let reason = TableIssueReason::Invalid(TableError::TooLarge);
                                sink.issue(Some(source.clone()), reason);
                            } else {
                                let parts = &mut drafts[table.id].parts;
                                parts.header_rows = table.header_rows();
                                parts.cells = table.cells;
                            }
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
        sink.issue(Some(source), TableIssueReason::Unreadable);
        return;
    }
    sink.add(drafts);
}

fn target(table: &mut OpenTable) -> Option<&mut CellText> {
    match table.cell.as_mut() {
        Some(cell) => Some(&mut cell.text),
        None => table.caption.as_mut(),
    }
}

fn push(table: &mut OpenTable, text: &str, in_text: bool) {
    if let Some(cell) = target(table).filter(|_| in_text) {
        cell.push(text);
    }
}
