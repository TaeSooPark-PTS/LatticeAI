use std::collections::BTreeMap;

use html5ever::tokenizer::{Tag, TagKind};

use super::{CellText, Draft, TableSink};
use crate::doc_ir::{Cell, TableFormat, TableSource, MAX_COVERED_SLOTS};

/// The limits browsers use for `colspan` and `rowspan`.
const MAX_COL_SPAN: u32 = 1_000;
const MAX_ROW_SPAN: u32 = 65_534;

struct OpenTable {
    id: usize,
    rows: u32,
    in_row: bool,
    col: u32,
    header_section: bool,
    header_rows: u32,
    cells: Vec<Cell>,
    /// First row below the cells that reach down into each column.
    busy_until: BTreeMap<u32, u32>,
    /// First cell of the row group being read.
    group: usize,
    cell: Option<(Cell, CellText)>,
    caption: Option<CellText>,
    caption_text: String,
    slots: u64,
    layout: bool,
    has_header_cell: bool,
    nested: bool,
}

impl OpenTable {
    fn new(id: usize, layout: bool) -> Self {
        Self {
            id,
            rows: 0,
            in_row: false,
            col: 0,
            header_section: false,
            header_rows: 0,
            cells: Vec::new(),
            busy_until: BTreeMap::new(),
            group: 0,
            cell: None,
            caption: None,
            caption_text: String::new(),
            slots: 0,
            layout,
            has_header_cell: false,
            nested: false,
        }
    }

    fn end_cell(&mut self) {
        if let Some((cell, text)) = self.cell.take() {
            self.cells.push(Cell {
                text: text.finish(),
                ..cell
            });
        }
    }

    fn end_row(&mut self) {
        self.end_cell();
        if std::mem::take(&mut self.in_row) {
            self.rows = self.rows.saturating_add(1);
            if self.header_section {
                self.header_rows = self.rows;
            }
        }
    }

    fn end_group(&mut self) {
        self.end_row();
        self.header_section = false;
        self.busy_until.clear();
        let group = std::mem::replace(&mut self.group, self.cells.len());
        for cell in &mut self.cells[group..] {
            cell.row_span = cell.row_span.min(self.rows.saturating_sub(cell.row).max(1));
        }
    }

    fn start_row(&mut self) {
        self.end_row();
        self.in_row = true;
        self.col = 0;
    }

    fn start_cell(&mut self, tag: &Tag) {
        if !self.in_row {
            self.start_row();
        }
        self.end_cell();
        let row = self.rows;
        while self
            .busy_until
            .get(&self.col)
            .is_some_and(|until| *until > row)
        {
            self.col += 1;
        }
        let col_span = span(tag, "colspan").clamp(1, MAX_COL_SPAN);
        let declared = span(tag, "rowspan");
        let row_span = if declared == 0 {
            MAX_ROW_SPAN
        } else {
            declared.min(MAX_ROW_SPAN)
        };
        self.slots += u64::from(col_span);
        if self.slots <= MAX_COVERED_SLOTS as u64 {
            for col in self.col..self.col + col_span {
                self.busy_until.insert(col, row.saturating_add(row_span));
            }
        }
        let mut cell = Cell::new(row, self.col, "").spanning(row_span, col_span);
        cell.header = &*tag.name == "th";
        self.has_header_cell |= cell.header;
        self.col += col_span;
        self.cell = Some((cell, CellText::default()));
    }

    fn end_caption(&mut self) {
        if let Some(caption) = self.caption.take() {
            self.caption_text = caption.finish();
        }
    }

    /// Whether the table only arranges other parts of the page.
    fn only_arranges(&self) -> bool {
        self.layout || (self.nested && !self.has_header_cell && self.caption_text.is_empty())
    }
}

fn attribute<'t>(tag: &'t Tag, name: &str) -> Option<&'t str> {
    tag.attrs
        .iter()
        .find(|attribute| &*attribute.name.local == name)
        .map(|attribute| attribute.value.as_ref())
}

fn span(tag: &Tag, name: &str) -> u32 {
    attribute(tag, name)
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(1)
}

/// Reads the tables of a page from the tokens that its text is read from.
///
/// Cells are placed as browsers place them: a cell takes the first column of its row that no
/// cell from above reaches into.
#[derive(Default)]
pub(in super::super) struct PageTables {
    drafts: Vec<Draft>,
    open: Vec<OpenTable>,
}

impl PageTables {
    fn text(&mut self) -> Option<&mut CellText> {
        let table = self.open.last_mut()?;
        table
            .caption
            .as_mut()
            .or(table.cell.as_mut().map(|(_, text)| text))
    }

    pub fn data(&mut self, data: &str) {
        let Some(text) = self.text() else {
            return;
        };
        let mut words = data.split_ascii_whitespace();
        if data.starts_with(|ch: char| ch.is_ascii_whitespace()) {
            text.space();
        }
        if let Some(first) = words.next() {
            text.push(first);
            for word in words {
                text.space();
                text.push(word);
            }
            if data.ends_with(|ch: char| ch.is_ascii_whitespace()) {
                text.space();
            }
        }
    }

    pub fn tag(&mut self, tag: &Tag) {
        let start = tag.kind == TagKind::StartTag;
        let name = tag.name.as_ref();
        match (name, start) {
            ("table", true) => {
                let id = self.drafts.len();
                let mut draft = Draft::new(TableSource::new(TableFormat::Html));
                if let Some(outer) = self.open.last_mut() {
                    outer.nested = true;
                    if let Some((cell, _)) = &outer.cell {
                        draft.parent = Some((outer.id, cell.row, cell.col));
                    }
                }
                self.drafts.push(draft);
                let layout = matches!(attribute(tag, "role"), Some("presentation" | "none"));
                self.open.push(OpenTable::new(id, layout));
            }
            ("table", false) => self.close(),
            ("p" | "div" | "li" | "br" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6", _) => {
                if let Some(text) = self.text() {
                    text.end_paragraph();
                }
            }
            _ => {
                let Some(table) = self.open.last_mut() else {
                    return;
                };
                match (name, start) {
                    ("caption", true) => table.caption = Some(CellText::default()),
                    ("caption", false) => table.end_caption(),
                    ("thead" | "tbody" | "tfoot", _) => {
                        table.end_caption();
                        table.end_group();
                        table.header_section =
                            start && name == "thead" && table.header_rows == table.rows;
                    }
                    ("tr", true) => {
                        table.end_caption();
                        table.start_row();
                    }
                    ("tr", false) => table.end_row(),
                    ("td" | "th", true) => {
                        table.end_caption();
                        table.start_cell(tag);
                    }
                    ("td" | "th", false) => table.end_cell(),
                    _ => {}
                }
            }
        }
    }

    fn close(&mut self) {
        let Some(mut table) = self.open.pop() else {
            return;
        };
        table.end_caption();
        table.end_group();
        if table.only_arranges() {
            return;
        }
        let parts = &mut self.drafts[table.id].parts;
        parts.header_rows = (table.header_rows > 0).then_some(table.header_rows);
        parts.caption = Some(table.caption_text).filter(|caption| !caption.is_empty());
        parts.cells = table.cells;
    }

    pub fn finish(mut self, sink: &mut TableSink) {
        while !self.open.is_empty() {
            self.close();
        }
        sink.add(self.drafts);
    }
}
