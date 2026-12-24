//! Static audit of spreadsheet formulas.
//!
//! The audit reads formulas and the results saved with them. It never calculates a formula and
//! never opens a macro. The same file always gives the same report.

pub mod formula;
mod graph;
mod model;
mod report;
mod resolve;
mod rules;
mod units;

#[cfg(test)]
mod tests;

pub use model::{
    Area, CellValue, DefinedName, NamedTable, Sheet, SheetCell, Workbook, WorkbookFormat,
};
pub use report::{AuditNote, AuditReport, CellAddress, Finding, Issue, NoteKind, Severity};
pub use units::{BuiltinUnits, Unit, UnitBasis, UnitReader, UnitUse};

use crate::parse::{read_workbook, ParseError};

/// Audits an XLSX or ODS file. Other files give `None`.
pub fn audit_spreadsheet(filename: &str, bytes: &[u8]) -> Result<Option<AuditReport>, ParseError> {
    Ok(read_workbook(filename, bytes)?.map(|workbook| audit_workbook(&workbook, &BuiltinUnits)))
}

/// Audits a workbook that was already read, with the caller's own way to recognise units.
pub fn audit_workbook(workbook: &Workbook, units: &dyn UnitReader) -> AuditReport {
    rules::audit(workbook, units)
}
