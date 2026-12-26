use super::{CellText, Draft, TableIssueReason, TableSink};
use crate::doc_ir::{Cell, TableFormat, TableSource};

const PARA_TEXT: u16 = 67;
const CTRL_HEADER: u16 = 71;
const LIST_HEADER: u16 = 72;
const TABLE: u16 = 77;
/// `tbl ` as the file stores it.
const TABLE_CONTROL: &[u8] = b" lbt";
/// Where the place of a cell starts in its list header.
const CELL_PLACE: usize = 8;

struct OpenTable {
    id: usize,
    level: u16,
    /// Whether the table record was read. Lists before it hold the caption.
    described: bool,
    cell: Option<(Cell, CellText)>,
    caption: Option<CellText>,
    damaged: bool,
}

/// Reads the tables of one HWP section from its records.
pub(in super::super) struct SectionTables {
    section: u32,
    drafts: Vec<Draft>,
    open: Vec<OpenTable>,
    damaged: usize,
}

fn place(payload: &[u8]) -> Option<Cell> {
    let field = |index: usize| {
        let at = CELL_PLACE + index * 2;
        let bytes = payload.get(at..at + 2)?;
        Some(u32::from(u16::from_le_bytes([bytes[0], bytes[1]])))
    };
    let (col, row, cols, rows) = (field(0)?, field(1)?, field(2)?, field(3)?);
    Some(Cell::new(row, col, "").spanning(rows.max(1), cols.max(1)))
}

impl SectionTables {
    pub fn new(section: u32) -> Self {
        Self {
            section,
            drafts: Vec::new(),
            open: Vec::new(),
            damaged: 0,
        }
    }

    pub fn record(&mut self, tag: u16, level: u16, payload: &[u8], text: Option<&str>) {
        while self.open.last().is_some_and(|table| level <= table.level) {
            self.close();
        }
        match tag {
            CTRL_HEADER if payload.starts_with(TABLE_CONTROL) => self.start_table(level),
            TABLE => {
                if let Some(table) = self.own(level) {
                    table.described = true;
                    if let Some(caption) = table.caption.take() {
                        let id = table.id;
                        self.set_caption(id, caption);
                    }
                }
            }
            LIST_HEADER => {
                let Some(table) = self.own(level) else {
                    return;
                };
                if !table.described {
                    table.caption = Some(CellText::default());
                    return;
                }
                let finished = table.cell.take();
                table.cell = place(payload).map(|cell| (cell, CellText::default()));
                table.damaged |= table.cell.is_none();
                let id = table.id;
                self.add_cell(id, finished);
            }
            PARA_TEXT => {
                let Some(table) = self.open.last_mut() else {
                    return;
                };
                let target = table
                    .cell
                    .as_mut()
                    .map(|(_, text)| text)
                    .or(table.caption.as_mut());
                if let (Some(target), Some(text)) = (target, text) {
                    target.push(text);
                    target.end_paragraph();
                }
            }
            _ => {}
        }
    }

    /// The innermost table when a record at `level` describes the table itself.
    fn own(&mut self, level: u16) -> Option<&mut OpenTable> {
        self.open
            .last_mut()
            .filter(|table| level == table.level.saturating_add(1))
    }

    fn start_table(&mut self, level: u16) {
        let id = self.drafts.len();
        let mut draft = Draft::new(TableSource {
            section: Some(self.section),
            ..TableSource::new(TableFormat::Hwp)
        });
        draft.parent = self.open.last().and_then(|outer| {
            let (cell, _) = outer.cell.as_ref()?;
            Some((outer.id, cell.row, cell.col))
        });
        self.drafts.push(draft);
        self.open.push(OpenTable {
            id,
            level,
            described: false,
            cell: None,
            caption: None,
            damaged: false,
        });
    }

    fn add_cell(&mut self, id: usize, finished: Option<(Cell, CellText)>) {
        if let Some((cell, text)) = finished {
            self.drafts[id].parts.cells.push(Cell {
                text: text.finish(),
                ..cell
            });
        }
    }

    fn set_caption(&mut self, id: usize, caption: CellText) {
        self.drafts[id].parts.caption = Some(caption.finish()).filter(|text| !text.is_empty());
    }

    fn close(&mut self) {
        let Some(table) = self.open.pop() else {
            return;
        };
        self.add_cell(table.id, table.cell);
        if table.damaged {
            self.drafts[table.id].parts.cells.clear();
            self.damaged += 1;
        }
    }

    pub fn finish(mut self, sink: &mut TableSink) {
        while !self.open.is_empty() {
            self.close();
        }
        for _ in 0..self.damaged {
            let source = TableSource {
                section: Some(self.section),
                ..TableSource::new(TableFormat::Hwp)
            };
            sink.issue(Some(source), TableIssueReason::Unreadable);
        }
        sink.add(self.drafts);
    }
}
