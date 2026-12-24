use serde::Serialize;

use super::formula::{column_name, sheet_name};
use super::model::{Area, Workbook, WorkbookFormat};
use super::units::UnitUse;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct CellAddress {
    pub sheet: String,
    /// The cell as a formula names it, such as `B3`, or an area such as `B3:B9`.
    pub cell: String,
}

impl std::fmt::Display for CellAddress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}!{}", sheet_name(&self.sheet), self.cell)
    }
}

pub(super) fn address(workbook: &Workbook, sheet: usize, row: u32, col: u32) -> CellAddress {
    CellAddress {
        sheet: workbook.sheets[sheet].name.clone(),
        cell: format!("{}{}", column_name(col), row + 1),
    }
}

pub(super) fn area_address(workbook: &Workbook, area: &Area) -> CellAddress {
    let mut output = address(workbook, area.sheet, area.first_row, area.first_col);
    if (area.first_row, area.first_col) != (area.last_row, area.last_col) {
        let last = address(workbook, area.sheet, area.last_row, area.last_col);
        output.cell = format!("{}:{}", output.cell, last.cell);
    }
    output
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Issue {
    /// Cells that depend on themselves, listed along one closed path.
    CircularReference {
        path: Vec<CellAddress>,
        /// All cells that take part, including those outside the path shown.
        members: usize,
        /// The workbook is set to calculate circular references repeatedly.
        iterative: bool,
    },
    /// The formula refers to something that was deleted or does not exist.
    BrokenReference { target: String },
    /// The saved result is an error. `source` is the cell the error came from, if it was elsewhere.
    ErrorValue {
        error: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        source: Option<CellAddress>,
    },
    /// Numbers written into the formula where a reader cannot see them.
    HardcodedConstant { constants: Vec<String> },
    /// A typed number in a row or column of copies of one formula.
    OverwrittenFormula { value: f64, expected: String },
    /// A formula that differs from the copies on both sides of it.
    InconsistentFormula { expected: String },
    /// The formula uses typed numbers in cells that are not shown.
    HiddenInput {
        inputs: Vec<CellAddress>,
        total: usize,
    },
    /// Numbers right next to a range that was probably meant to include them.
    RangeOmission {
        range: CellAddress,
        omitted: CellAddress,
    },
    /// Values of different kinds or scales are added, compared or aggregated.
    UnitMismatch { left: UnitUse, right: UnitUse },
    /// The formula gives one unit and its own cell is labelled with another.
    ResultUnitMismatch {
        computed: UnitUse,
        declared: UnitUse,
    },
}

impl Issue {
    pub fn severity(&self) -> Severity {
        match self {
            Self::CircularReference {
                iterative: false, ..
            }
            | Self::BrokenReference { .. }
            | Self::ErrorValue { .. }
            | Self::UnitMismatch { .. }
            | Self::ResultUnitMismatch { .. } => Severity::Error,
            Self::CircularReference { .. }
            | Self::OverwrittenFormula { .. }
            | Self::InconsistentFormula { .. }
            | Self::RangeOmission { .. } => Severity::Warning,
            Self::HardcodedConstant { .. } | Self::HiddenInput { .. } => Severity::Info,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub at: CellAddress,
    pub severity: Severity,
    /// The formula in Excel notation, without `=`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    #[serde(flatten)]
    pub issue: Issue,
}

/// Why part of the workbook could not be judged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NoteKind {
    /// The formula could not be read, so no rule was applied to it.
    UnreadFormula { formula: String },
    /// The formula reads another file, which was not opened.
    ExternalReference { book: String },
    /// The formula builds a reference while it runs, so its inputs are not all known.
    DynamicReference { function: String },
    /// The name is not defined in the workbook.
    UndefinedName { name: String },
    /// The search for circular references stopped before every formula was followed.
    GraphLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditNote {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<CellAddress>,
    #[serde(flatten)]
    pub kind: NoteKind,
}

/// The result of an audit. No finding means "clean" only where `notes` names no gap.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AuditReport {
    pub format: WorkbookFormat,
    pub sheets: usize,
    pub cells: usize,
    pub formulas: usize,
    /// Package parts with macros. They were not opened.
    pub macro_parts: Vec<String>,
    pub findings: Vec<Finding>,
    pub notes: Vec<AuditNote>,
}
