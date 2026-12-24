use std::collections::BTreeMap;

use serde::Serialize;

use super::formula::Dialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookFormat {
    Xlsx,
    Ods,
}

impl WorkbookFormat {
    pub fn dialect(self) -> Dialect {
        match self {
            Self::Xlsx => Dialect::Excel,
            Self::Ods => Dialect::OpenFormula,
        }
    }
}

/// The value a cell holds. For a formula it is the result that was saved with the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum CellValue {
    #[default]
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SheetCell {
    pub value: CellValue,
    /// The formula as the file writes it. Shared formulas are written out for every cell.
    pub formula: Option<String>,
    /// The unit that the number format shows, such as `₩` or `%`.
    pub format_unit: Option<String>,
    /// The number format shows nothing.
    pub masked: bool,
    /// The cell is filled by an array formula or a data table and cannot be edited alone.
    pub in_array: bool,
}

/// A rectangle of one sheet, counted from zero with both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Area {
    pub sheet: usize,
    pub first_col: u32,
    pub last_col: u32,
    pub first_row: u32,
    pub last_row: u32,
}

impl Area {
    pub fn contains(&self, sheet: usize, row: u32, col: u32) -> bool {
        self.sheet == sheet
            && (self.first_row..=self.last_row).contains(&row)
            && (self.first_col..=self.last_col).contains(&col)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    pub hidden: bool,
    /// Cells by row and column, counted from zero.
    pub cells: BTreeMap<(u32, u32), SheetCell>,
    /// First and last row of every hidden block.
    pub hidden_rows: Vec<(u32, u32)>,
    pub hidden_cols: Vec<(u32, u32)>,
}

impl Sheet {
    pub fn is_hidden(&self, row: u32, col: u32) -> bool {
        let within = |blocks: &[(u32, u32)], at: u32| {
            blocks
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&at))
        };
        self.hidden || within(&self.hidden_rows, row) || within(&self.hidden_cols, col)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DefinedName {
    pub name: String,
    /// The sheet the name belongs to, or `None` for the whole workbook.
    pub sheet: Option<usize>,
    pub formula: String,
}

/// An Excel table that structured references name.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedTable {
    pub name: String,
    pub area: Area,
    pub columns: Vec<String>,
    pub header_rows: u32,
    pub totals_rows: u32,
}

/// A spreadsheet as stored, with its macros left unread.
#[derive(Debug, Clone, PartialEq)]
pub struct Workbook {
    pub format: WorkbookFormat,
    pub sheets: Vec<Sheet>,
    pub names: Vec<DefinedName>,
    pub tables: Vec<NamedTable>,
    /// The workbook allows circular references and calculates them repeatedly.
    pub iterative: bool,
    /// Package parts that hold macros. They are listed and never opened.
    pub macro_parts: Vec<String>,
}
