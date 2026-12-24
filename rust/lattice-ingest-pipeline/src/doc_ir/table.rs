use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// Most grid positions that merged cells of one table may cover besides their anchors.
pub const MAX_COVERED_SLOTS: usize = 4_000_000;

/// Most positions in the rows of one table that hold any cell.
const MAX_ROW_SLOTS: u64 = 8_000_000;
/// Most text bytes that repeating merged cells over their positions may add.
const MAX_REPEATED_BYTES: u64 = 64 * 1024 * 1024;

/// A rectangle in points on the page as displayed, with the origin at the bottom left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// One cell, stored once at its top-left position. Rows and columns count from zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub row: u32,
    pub col: u32,
    pub row_span: u32,
    pub col_span: u32,
    pub text: String,
    /// The document itself marks this cell as a header.
    #[serde(default)]
    pub header: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
}

impl Cell {
    pub fn new(row: u32, col: u32, text: impl Into<String>) -> Self {
        Self {
            row,
            col,
            row_span: 1,
            col_span: 1,
            text: text.into(),
            header: false,
            bbox: None,
        }
    }

    pub fn spanning(mut self, rows: u32, cols: u32) -> Self {
        self.row_span = rows;
        self.col_span = cols;
        self
    }

    pub fn is_merged(&self) -> bool {
        self.row_span > 1 || self.col_span > 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableFormat {
    Docx,
    Xlsx,
    Hwpx,
    Pdf,
    Html,
    Pptx,
    Hwp,
}

/// The cell that contains a nested table. `table` is the parent's position in the table list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParentCell {
    pub table: usize,
    pub row: u32,
    pub col: u32,
}

/// Where a table was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSource {
    pub format: TableFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// Sheet row and column of the table's first cell, counted from zero.
    #[serde(default)]
    pub origin: (u32, u32),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ParentCell>,
}

impl TableSource {
    pub fn new(format: TableFormat) -> Self {
        Self {
            format,
            page: None,
            section: None,
            sheet: None,
            origin: (0, 0),
            parent: None,
        }
    }
}

/// How the number of header rows is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderBasis {
    /// The document marks them.
    Declared,
    /// Worked out from the merged cells at the top of the table.
    Inferred,
}

/// Something a reader of the table should know. Nothing is dropped or repaired without a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TableNote {
    /// Text stored under a merged cell, which the source application does not show.
    CoveredText { row: u32, col: u32, text: String },
    /// A cell continues a merge that does not exist above it, so it stands alone.
    BrokenMerge { row: u32, col: u32 },
    /// The text of this cell may belong partly to a neighbour.
    UncertainText { row: u32, col: u32 },
    /// Columns come from text alignment alone, so merged cells cannot be seen.
    SpansUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TableError {
    #[error("the table has no cells")]
    Empty,
    #[error("the cell at row {row}, column {col} has an invalid span")]
    Span { row: u32, col: u32 },
    #[error("two cells claim row {row}, column {col}")]
    Overlap { row: u32, col: u32 },
    #[error("merged cells cover too many positions")]
    TooLarge,
}

/// The stored form of a [`Table`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableParts {
    pub source: TableSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// Header rows the document declares. `None` lets the table work them out.
    #[serde(default)]
    pub header_rows: Option<u32>,
    pub cells: Vec<Cell>,
    #[serde(default)]
    pub notes: Vec<TableNote>,
}

impl TableParts {
    pub fn new(source: TableSource, cells: Vec<Cell>) -> Self {
        Self {
            source,
            caption: None,
            bbox: None,
            header_rows: None,
            cells,
            notes: Vec::new(),
        }
    }
}

/// A table whose merged cells are kept as spans.
///
/// Building one checks that no two cells claim the same grid position. A position that no cell
/// claims stays absent instead of becoming an empty cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "TableParts", into = "TableParts")]
pub struct Table {
    parts: TableParts,
    rows: u32,
    cols: u32,
    header_rows: u32,
    covered: HashMap<(u32, u32), usize>,
    filled_rows: Vec<u32>,
}

impl TryFrom<TableParts> for Table {
    type Error = TableError;

    fn try_from(mut parts: TableParts) -> Result<Self, TableError> {
        if parts.cells.is_empty() {
            return Err(TableError::Empty);
        }
        parts.cells.sort_by_key(|cell| (cell.row, cell.col));
        let (mut rows, mut cols, mut area, mut repeated) = (0u32, 0u32, 0u64, 0u64);
        for cell in &parts.cells {
            let (row, col) = (cell.row, cell.col);
            let invalid = TableError::Span { row, col };
            if cell.row_span == 0 || cell.col_span == 0 {
                return Err(invalid);
            }
            rows = rows.max(row.checked_add(cell.row_span).ok_or(invalid)?);
            cols = cols.max(col.checked_add(cell.col_span).ok_or(invalid)?);
            let extra = u64::from(cell.row_span) * u64::from(cell.col_span) - 1;
            area = area.saturating_add(extra);
            repeated = repeated.saturating_add(extra.saturating_mul(cell.text.len() as u64));
            if area > MAX_COVERED_SLOTS as u64 || repeated > MAX_REPEATED_BYTES {
                return Err(TableError::TooLarge);
            }
        }
        if let Some(pair) = parts
            .cells
            .windows(2)
            .find(|pair| (pair[0].row, pair[0].col) == (pair[1].row, pair[1].col))
        {
            return Err(TableError::Overlap {
                row: pair[1].row,
                col: pair[1].col,
            });
        }
        let mut covered = HashMap::new();
        for (index, cell) in parts
            .cells
            .iter()
            .enumerate()
            .filter(|(_, cell)| cell.is_merged())
        {
            for row in cell.row..cell.row + cell.row_span {
                for col in cell.col..cell.col + cell.col_span {
                    if (row, col) == (cell.row, cell.col) {
                        continue;
                    }
                    let anchored = anchor_at(&parts.cells, row, col).is_some();
                    if anchored || covered.insert((row, col), index).is_some() {
                        return Err(TableError::Overlap { row, col });
                    }
                }
            }
        }
        let mut filled_rows: Vec<u32> = parts
            .cells
            .iter()
            .flat_map(|cell| cell.row..cell.row + cell.row_span)
            .collect();
        filled_rows.sort_unstable();
        filled_rows.dedup();
        if filled_rows.len() as u64 * u64::from(cols) > MAX_ROW_SLOTS {
            return Err(TableError::TooLarge);
        }
        let header_rows = match parts.header_rows {
            Some(declared) => declared.min(rows),
            None => inferred_header_rows(&parts.cells, rows, cols),
        };
        Ok(Self {
            parts,
            rows,
            cols,
            header_rows,
            covered,
            filled_rows,
        })
    }
}

impl From<Table> for TableParts {
    fn from(table: Table) -> Self {
        table.parts
    }
}

fn anchor_at(cells: &[Cell], row: u32, col: u32) -> Option<usize> {
    cells
        .binary_search_by_key(&(row, col), |cell| (cell.row, cell.col))
        .ok()
}

/// A first row whose cells span rows or columns continues into the rows below it.
fn inferred_header_rows(cells: &[Cell], rows: u32, cols: u32) -> u32 {
    if rows < 2 {
        return 0;
    }
    let mut count = 1;
    let mut start = 0;
    while start < count && count < rows {
        let first = cells.partition_point(|cell| cell.row < start);
        for cell in cells[first..].iter().take_while(|cell| cell.row == start) {
            let grouping = u32::from(cell.col_span > 1 && cols > 1);
            count = count
                .max(cell.row + cell.row_span)
                .max(start + 1 + grouping);
        }
        start += 1;
    }
    if count < rows {
        count
    } else {
        1
    }
}

impl Table {
    pub fn new(parts: TableParts) -> Result<Self, TableError> {
        Self::try_from(parts)
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    /// Cells in reading order.
    pub fn cells(&self) -> &[Cell] {
        &self.parts.cells
    }

    pub fn source(&self) -> &TableSource {
        &self.parts.source
    }

    pub fn caption(&self) -> Option<&str> {
        self.parts.caption.as_deref()
    }

    pub fn bbox(&self) -> Option<BBox> {
        self.parts.bbox
    }

    pub fn notes(&self) -> &[TableNote] {
        &self.parts.notes
    }

    pub fn header_rows(&self) -> u32 {
        self.header_rows
    }

    pub fn header_basis(&self) -> HeaderBasis {
        if self.parts.header_rows.is_some() {
            HeaderBasis::Declared
        } else {
            HeaderBasis::Inferred
        }
    }

    /// The cell that covers a grid position, whether it starts there or is merged over it.
    pub fn cell_at(&self, row: u32, col: u32) -> Option<&Cell> {
        anchor_at(&self.parts.cells, row, col)
            .or_else(|| self.covered.get(&(row, col)).copied())
            .map(|index| &self.parts.cells[index])
    }

    /// Rows that hold at least one cell. A sparse sheet may have far fewer than [`Table::rows`].
    pub fn filled_rows(&self) -> &[u32] {
        &self.filled_rows
    }

    /// The texts of one row. A merged cell gives its text at every position it covers.
    pub fn row(&self, row: u32) -> Vec<&str> {
        (0..self.cols)
            .map(|col| self.cell_at(row, col).map_or("", |cell| cell.text.as_str()))
            .collect()
    }

    /// Header texts above a column, from the outermost group to the column itself.
    ///
    /// A cell across the whole table is a title and is left out.
    pub fn column_path(&self, col: u32) -> Vec<&str> {
        let mut path = Vec::new();
        let mut row = 0;
        while row < self.header_rows {
            let Some(cell) = self.cell_at(row, col) else {
                row += 1;
                continue;
            };
            let title = self.cols > 1 && cell.col_span == self.cols;
            if !title && !cell.text.is_empty() {
                path.push(cell.text.as_str());
            }
            row = cell.row + cell.row_span;
        }
        path
    }

    /// One unique, non-empty name per column, usable as a field name.
    pub fn column_labels(&self) -> Vec<String> {
        let mut used = HashSet::new();
        (0..self.cols)
            .map(|col| {
                let path = self.column_path(col);
                let base = if path.is_empty() {
                    format!("Column {}", col + 1)
                } else {
                    path.join(" / ").replace('\n', " ")
                };
                let mut name = base.clone();
                let mut copy = 1;
                while !used.insert(name.clone()) {
                    copy += 1;
                    name = format!("{base} ({copy})");
                }
                name
            })
            .collect()
    }

    /// Texts of the cells marked as headers on a data row, from left to right.
    pub fn row_path(&self, row: u32) -> Vec<&str> {
        let mut path = Vec::new();
        let mut col = 0;
        while col < self.cols && row >= self.header_rows {
            match self.cell_at(row, col) {
                Some(cell) => {
                    if cell.header && !cell.text.is_empty() {
                        path.push(cell.text.as_str());
                    }
                    col = cell.col + cell.col_span;
                }
                None => col += 1,
            }
        }
        path
    }

    /// The position as the source names it: `B3` on a sheet, `R3C2` elsewhere.
    pub fn reference(&self, row: u32, col: u32) -> String {
        let source = self.source();
        let row = u64::from(row) + u64::from(source.origin.0) + 1;
        let mut col = u64::from(col) + u64::from(source.origin.1) + 1;
        if source.format != TableFormat::Xlsx {
            return format!("R{row}C{col}");
        }
        let mut letters = Vec::new();
        while col > 0 {
            col -= 1;
            letters.push(char::from(b'A' + (col % 26) as u8));
            col /= 26;
        }
        letters.reverse();
        let letters: String = letters.into_iter().collect();
        format!("{letters}{row}")
    }
}
