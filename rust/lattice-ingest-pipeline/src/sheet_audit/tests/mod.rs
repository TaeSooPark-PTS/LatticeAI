mod files;
mod formulas;
mod rules;

use std::collections::BTreeMap;

use super::*;

/// Builds a sheet from rows of cells: `=` starts a formula, `#` an error, digits a number.
fn sheet(name: &str, rows: &[&[&str]]) -> Sheet {
    let mut cells = BTreeMap::new();
    for (row, values) in rows.iter().enumerate() {
        for (col, text) in values.iter().enumerate() {
            if !text.is_empty() {
                cells.insert((row as u32, col as u32), cell(text));
            }
        }
    }
    Sheet {
        name: name.into(),
        cells,
        ..Sheet::default()
    }
}

fn cell(text: &str) -> SheetCell {
    let mut output = SheetCell::default();
    if let Some(formula) = text.strip_prefix('=') {
        output.formula = Some(formula.into());
        output.value = CellValue::Number(0.0);
    } else if text.starts_with('#') {
        output.value = CellValue::Error(text.into());
    } else if let Ok(number) = text.parse() {
        output.value = CellValue::Number(number);
    } else {
        output.value = CellValue::Text(text.into());
    }
    output
}

fn workbook(sheets: Vec<Sheet>) -> Workbook {
    Workbook {
        format: WorkbookFormat::Xlsx,
        sheets,
        names: Vec::new(),
        tables: Vec::new(),
        iterative: false,
        macro_parts: Vec::new(),
    }
}

fn audited(rows: &[&[&str]]) -> AuditReport {
    audit_workbook(&workbook(vec![sheet("S", rows)]), &BuiltinUnits)
}

/// The findings as `cell kind`, without the ones about constants.
fn kinds(report: &AuditReport) -> Vec<String> {
    report
        .findings
        .iter()
        .filter(|finding| !matches!(finding.issue, Issue::HardcodedConstant { .. }))
        .map(|finding| {
            let value = serde_json::to_value(finding).expect("json");
            format!(
                "{} {}",
                finding.at.cell,
                value["kind"].as_str().expect("kind")
            )
        })
        .collect()
}
