use quick_xml::events::BytesStart;

use super::super::ooxml::{attribute, Xml};
use super::super::ParseError;
use super::{CellText, Draft, TableSink};
use crate::doc_ir::{Cell, TableFormat, TableNote, TableSource};

struct OpenCell {
    cell: Cell,
    covered: bool,
    text: CellText,
}

/// Reads the tables of one slide while the slide's text is read.
///
/// PowerPoint writes every place of the grid and marks the places that a merged cell covers, so
/// the position of a cell is its place in the row.
pub(in super::super) struct SlideTables {
    page: u32,
    drafts: Vec<Draft>,
    row: u32,
    col: u32,
    table_depth: Option<usize>,
    text_depth: Option<usize>,
    open: Option<OpenCell>,
}

fn number(tag: &BytesStart<'_>, name: &str) -> Result<u32, ParseError> {
    Ok(attribute(tag, name)?
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(1)
        .max(1))
}

fn enabled(tag: &BytesStart<'_>, name: &str) -> Result<bool, ParseError> {
    Ok(matches!(
        attribute(tag, name)?.as_deref(),
        Some("1" | "true" | "on")
    ))
}

impl SlideTables {
    pub fn new(page: u32) -> Self {
        Self {
            page,
            drafts: Vec::new(),
            row: 0,
            col: 0,
            table_depth: None,
            text_depth: None,
            open: None,
        }
    }

    fn start(&mut self, tag: &BytesStart<'_>, depth: usize) -> Result<(), ParseError> {
        let name = tag.local_name();
        let name = name.as_ref();
        if name == "tbl" && self.table_depth.is_none() {
            self.table_depth = Some(depth);
            (self.row, self.col) = (0, 0);
            self.drafts.push(Draft::new(TableSource {
                page: Some(self.page),
                ..TableSource::new(TableFormat::Pptx)
            }));
            return Ok(());
        }
        let Some(table) = self.table_depth else {
            return Ok(());
        };
        match name {
            "tblPr" if depth == table + 1 && enabled(tag, "firstRow")? => {
                if let Some(draft) = self.drafts.last_mut() {
                    draft.parts.header_rows = Some(1);
                }
            }
            "tr" if depth == table + 1 => self.col = 0,
            "tc" if depth == table + 2 => {
                let (rows, cols) = (number(tag, "rowSpan")?, number(tag, "gridSpan")?);
                self.open = Some(OpenCell {
                    cell: Cell::new(self.row, self.col, "").spanning(rows, cols),
                    covered: enabled(tag, "hMerge")? || enabled(tag, "vMerge")?,
                    text: CellText::default(),
                });
            }
            "t" => self.text_depth = Some(depth),
            "br" => {
                if let Some(open) = &mut self.open {
                    open.text.push("\n");
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn end(&mut self, name: &str, depth: usize) {
        if self.text_depth == Some(depth) {
            self.text_depth = None;
        }
        let Some(table) = self.table_depth else {
            return;
        };
        match name {
            "p" => {
                if let Some(open) = &mut self.open {
                    open.text.end_paragraph();
                }
            }
            "tc" if depth == table + 2 => {
                let (Some(open), Some(draft)) = (self.open.take(), self.drafts.last_mut()) else {
                    return;
                };
                let text = open.text.finish();
                if !open.covered {
                    draft.parts.cells.push(Cell { text, ..open.cell });
                } else if !text.is_empty() {
                    let (row, col) = (self.row, self.col);
                    draft
                        .parts
                        .notes
                        .push(TableNote::CoveredText { row, col, text });
                }
                self.col = self.col.saturating_add(1);
            }
            "tr" if depth == table + 1 => self.row = self.row.saturating_add(1),
            "tbl" if depth == table => self.table_depth = None,
            _ => {}
        }
    }

    pub fn event(&mut self, event: &Xml<'_>, depth: usize) -> Result<(), ParseError> {
        match event {
            Xml::Start(tag) => self.start(tag, depth)?,
            Xml::Text(text) if self.text_depth == Some(depth) => {
                if let Some(open) = &mut self.open {
                    open.text.push(text);
                }
            }
            Xml::End(name) => self.end(name, depth),
            _ => {}
        }
        Ok(())
    }

    pub fn finish(self, sink: &mut TableSink) {
        sink.add(self.drafts);
    }
}
