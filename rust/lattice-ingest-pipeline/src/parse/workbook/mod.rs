mod edit;
mod ods;
mod xlsx;

pub use edit::{change_workbook, ChangedWorkbook, SheetChange, SheetChangeKind, SheetEditError};

use super::{archive::Archive, ParseError, INPUT_LIMIT};
use crate::sheet_audit::{SheetCell, Workbook};

const MAX_CELLS: usize = 2_000_000;

/// Reads the cells and formulas of an XLSX or ODS file. Other files give `None`.
///
/// Macros are listed by name only. Nothing in the file is run or calculated.
pub fn read_workbook(filename: &str, bytes: &[u8]) -> Result<Option<Workbook>, ParseError> {
    let ext = lattice_base::pystr::py_suffix(filename).to_ascii_lowercase();
    let ods = matches!(ext.as_str(), ".ods" | ".ots");
    if !ods && !matches!(ext.as_str(), ".xlsx" | ".xlsm" | ".xltx" | ".xltm") {
        return Ok(None);
    }
    lattice_knowledge::archive_limits::check_size(bytes.len() as u64, INPUT_LIMIT)
        .map_err(|_| ParseError::Limit)?;
    let archive = Archive::open(bytes)?;
    let macro_parts = archive
        .names()
        .iter()
        .filter(|name| is_macro_part(name))
        .cloned()
        .collect();
    if ods {
        ods::read(archive, macro_parts).map(Some)
    } else {
        xlsx::read(bytes, macro_parts).map(Some)
    }
}

fn is_macro_part(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or_default();
    !file.is_empty()
        && (file.starts_with("vbaproject")
            || lower.contains("/macrosheets/")
            || lower.starts_with("basic/")
            || lower.starts_with("scripts/"))
}

/// What a number format tells about the stored number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FormatInfo {
    unit: Option<String>,
    masked: bool,
}

/// Reads the unit out of an Excel format code such as `#,##0"원"` or `[$€-407]0.00`.
fn format_info(code: &str) -> FormatInfo {
    if !code.is_empty() && code.chars().all(|ch| ch == ';') {
        return FormatInfo {
            unit: None,
            masked: true,
        };
    }
    let mut unit = String::new();
    let (mut commas, mut digits) = (0u32, false);
    let mut chars = code.chars();
    while let Some(ch) = chars.next() {
        match ch {
            ';' => break,
            '"' => unit.extend(chars.by_ref().take_while(|ch| *ch != '"')),
            '\\' => unit.extend(chars.next()),
            '_' | '*' => {
                chars.next();
            }
            '[' => {
                let inside: String = chars.by_ref().take_while(|ch| *ch != ']').collect();
                if let Some(currency) = inside.strip_prefix('$') {
                    unit.push_str(currency.split('-').next().unwrap_or_default());
                }
            }
            '0' | '#' | '?' => {
                digits = true;
                commas = 0;
            }
            ',' if digits => commas += 1,
            '%' => unit.push('%'),
            '$' | '₩' | '€' | '£' | '¥' => unit.push(ch),
            _ => {}
        }
    }
    let unit = unit.trim();
    FormatInfo {
        // WHY: a trailing comma shows thousands, so the shown unit is not the stored one.
        unit: (commas == 0 && digits && !unit.is_empty()).then(|| unit.to_string()),
        masked: false,
    }
}

fn insert(
    sheet: &mut crate::sheet_audit::Sheet,
    total: &mut usize,
    at: (u32, u32),
    cell: SheetCell,
) -> Result<(), ParseError> {
    *total += 1;
    if *total > MAX_CELLS {
        return Err(ParseError::Limit);
    }
    match sheet.cells.insert(at, cell) {
        Some(_) => Err(ParseError::Xml),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_codes_give_the_stored_unit() {
        let unit = |code| format_info(code).unit;
        assert_eq!(unit("#,##0\"원\"").as_deref(), Some("원"));
        assert_eq!(unit("[$€-407]#,##0.00").as_deref(), Some("€"));
        assert_eq!(unit("\"$\"#,##0_);(\"$\"#,##0)").as_deref(), Some("$"));
        assert_eq!(unit("0.0%").as_deref(), Some("%"));
        assert_eq!(unit("[Red]#,##0"), None);
        assert_eq!(unit("#,##0,\"천원\""), None);
        assert_eq!(unit("General"), None);
        assert!(format_info(";;;").masked);
    }
}
