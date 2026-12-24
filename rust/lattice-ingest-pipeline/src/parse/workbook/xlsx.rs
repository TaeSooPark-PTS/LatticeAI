use std::collections::HashMap;

use quick_xml::events::BytesStart;
use zip::result::ZipError;

use super::super::ooxml::{
    attribute, relationship_id, required, visit, Package, Relationship, Xml,
};
use super::super::xlsx::{coordinates, shared_strings};
use super::super::ParseError;
use super::{format_info, insert, FormatInfo};
use crate::sheet_audit::formula::{parse, render, shifted, Dialect, Expr, MAX_COLS, MAX_ROWS};
use crate::sheet_audit::{
    Area, CellValue, DefinedName, NamedTable, Sheet, SheetCell, Workbook, WorkbookFormat,
};

struct SheetEntry {
    name: String,
    id: String,
    hidden: bool,
}

pub(super) fn read(bytes: &[u8], macro_parts: Vec<String>) -> Result<Workbook, ParseError> {
    let mut package = Package::open(bytes)?;
    let root = package.relationships("")?;
    let main = root
        .values()
        .find(|rel| rel.relation_type.ends_with("/officeDocument"))
        .ok_or(ParseError::Xml)?;
    let relations = package.relationships(&main.path)?;
    let xml = package.part(&main.path)?;
    let mut entries: Vec<SheetEntry> = Vec::new();
    let mut names: Vec<(Option<usize>, DefinedName)> = Vec::new();
    let mut in_name = false;
    let mut iterative = false;
    visit(&xml, "workbook", |event, depth| {
        match event {
            Xml::Start(tag) => match (tag.local_name().as_ref(), depth) {
                ("sheet", 3) => entries.push(SheetEntry {
                    name: required(tag, "name")?,
                    id: relationship_id(tag)?,
                    hidden: matches!(
                        attribute(tag, "state")?.as_deref(),
                        Some("hidden" | "veryHidden")
                    ),
                }),
                ("calcPr", 2) => iterative = flag(tag, "iterate")?,
                ("definedName", 3) => {
                    in_name = true;
                    let sheet = attribute(tag, "localSheetId")?
                        .map(|id| id.parse().map_err(|_| ParseError::Xml))
                        .transpose()?;
                    names.push((
                        sheet,
                        DefinedName {
                            name: required(tag, "name")?,
                            sheet: None,
                            formula: String::new(),
                        },
                    ));
                }
                _ => {}
            },
            Xml::Text(text) if in_name => {
                if let Some((_, name)) = names.last_mut() {
                    name.formula.push_str(text);
                }
            }
            Xml::End("definedName") => in_name = false,
            _ => {}
        }
        Ok(())
    })?;
    let related = |suffix| {
        relations
            .values()
            .find(|rel| rel.relation_type.ends_with(suffix))
    };
    let strings = related("/sharedStrings")
        .map(|rel| package.part(&rel.path).and_then(|xml| shared_strings(&xml)))
        .transpose()?
        .unwrap_or_default();
    let formats = related("/styles")
        .map(|rel| package.part(&rel.path).and_then(|xml| cell_formats(&xml)))
        .transpose()?
        .unwrap_or_default();

    let mut sheets = Vec::new();
    let mut tables = Vec::new();
    let mut positions = HashMap::new();
    let mut total = 0;
    for (index, entry) in entries.into_iter().enumerate() {
        let part = relations.get(&entry.id).ok_or(ParseError::Xml)?;
        if !part.relation_type.ends_with("/worksheet") {
            continue;
        }
        positions.insert(index, sheets.len());
        let xml = package.part(&part.path)?;
        let mut sheet = Sheet {
            name: entry.name,
            hidden: entry.hidden,
            ..Sheet::default()
        };
        let table_ids = read_sheet(&xml, &strings, &formats, &mut sheet, &mut total)?;
        if !table_ids.is_empty() {
            let links = sheet_relations(&mut package, &part.path)?;
            for id in table_ids {
                let link = links.get(&id).ok_or(ParseError::Xml)?;
                let xml = package.part(&link.path)?;
                tables.push(read_table(&xml, sheets.len())?);
            }
        }
        sheets.push(sheet);
    }
    let names = names
        .into_iter()
        .filter_map(|(local, name)| match local {
            None => Some(name),
            Some(index) => positions.get(&index).map(|sheet| DefinedName {
                sheet: Some(*sheet),
                ..name
            }),
        })
        .collect();
    Ok(Workbook {
        format: WorkbookFormat::Xlsx,
        sheets,
        names,
        tables,
        iterative,
        macro_parts,
    })
}

fn sheet_relations(
    package: &mut Package<'_>,
    path: &str,
) -> Result<HashMap<String, Relationship>, ParseError> {
    match package.relationships(path) {
        Err(ParseError::Package(ZipError::FileNotFound)) => Ok(HashMap::new()),
        result => result,
    }
}

fn flag(tag: &BytesStart<'_>, name: &str) -> Result<bool, ParseError> {
    Ok(matches!(
        attribute(tag, name)?.as_deref(),
        Some("1" | "true")
    ))
}

fn number<T: std::str::FromStr>(tag: &BytesStart<'_>, name: &str) -> Result<Option<T>, ParseError> {
    attribute(tag, name)?
        .map(|value| value.trim().parse().map_err(|_| ParseError::Xml))
        .transpose()
}

fn cell_formats(xml: &[u8]) -> Result<Vec<FormatInfo>, ParseError> {
    let mut custom = HashMap::new();
    let mut ids = Vec::new();
    let mut in_cells = false;
    visit(xml, "styleSheet", |event, depth| {
        match event {
            Xml::Start(tag) => match (tag.local_name().as_ref(), depth) {
                ("cellXfs", 2) => in_cells = true,
                ("numFmt", 3) => {
                    let id: u32 = number(tag, "numFmtId")?.ok_or(ParseError::Xml)?;
                    custom.insert(id, format_info(&required(tag, "formatCode")?));
                }
                ("xf", 3) if in_cells => ids.push(number::<u32>(tag, "numFmtId")?.unwrap_or(0)),
                _ => {}
            },
            Xml::End("cellXfs") if depth == 2 => in_cells = false,
            _ => {}
        }
        Ok(())
    })?;
    Ok(ids
        .into_iter()
        .map(|id| match custom.get(&id) {
            Some(info) => info.clone(),
            None if matches!(id, 9 | 10) => format_info("0%"),
            None => FormatInfo::default(),
        })
        .collect())
}

fn position(reference: &str) -> Result<(u32, u32), ParseError> {
    let (row, col) = coordinates(reference)?;
    let row = u32::try_from(row).map_err(|_| ParseError::Limit)?;
    let col = u32::try_from(col).map_err(|_| ParseError::Limit)?;
    if (1..=MAX_ROWS).contains(&row) && (1..=MAX_COLS).contains(&col) {
        Ok((row - 1, col - 1))
    } else {
        Err(ParseError::Limit)
    }
}

fn area(reference: &str, sheet: usize) -> Result<Area, ParseError> {
    let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
    let (first, last) = (position(first)?, position(last)?);
    Ok(Area {
        sheet,
        first_row: first.0.min(last.0),
        last_row: first.0.max(last.0),
        first_col: first.1.min(last.1),
        last_col: first.1.max(last.1),
    })
}

#[derive(Default)]
struct OpenCell {
    at: (u32, u32),
    kind: String,
    style: usize,
    value: String,
    inline: String,
    formula: Option<OpenFormula>,
}

#[derive(Default)]
struct OpenFormula {
    kind: String,
    area: Option<String>,
    shared: Option<u32>,
    text: String,
}

/// A formula that other cells repeat, relative to the cell that holds it.
struct Master {
    at: (u32, u32),
    text: String,
    expr: Option<Expr>,
}

fn value(cell: &OpenCell, strings: &[String]) -> Result<CellValue, ParseError> {
    let text = cell.value.as_str();
    Ok(match cell.kind.as_str() {
        "inlineStr" => CellValue::Text(cell.inline.clone()),
        "str" => CellValue::Text(text.to_string()),
        _ if text.is_empty() => CellValue::Empty,
        "s" => {
            let index: usize = text.parse().map_err(|_| ParseError::Xml)?;
            CellValue::Text(strings.get(index).ok_or(ParseError::Xml)?.clone())
        }
        "b" => CellValue::Bool(text == "1"),
        "e" => CellValue::Error(text.to_string()),
        "d" => CellValue::Text(text.to_string()),
        "n" | "" => CellValue::Number(text.trim().parse().map_err(|_| ParseError::Xml)?),
        _ => return Err(ParseError::Xml),
    })
}

fn read_sheet(
    xml: &[u8],
    strings: &[String],
    formats: &[FormatInfo],
    sheet: &mut Sheet,
    total: &mut usize,
) -> Result<Vec<String>, ParseError> {
    let mut row = None::<u32>;
    let mut next_col = 0;
    let mut open = None::<OpenCell>;
    let mut target = None;
    let mut phonetic = false;
    let mut masters: HashMap<u32, Master> = HashMap::new();
    let mut arrays: Vec<(Area, Option<String>)> = Vec::new();
    let mut table_ids = Vec::new();
    visit(xml, "worksheet", |event, depth| {
        match event {
            Xml::Start(tag) => match (tag.local_name().as_ref(), depth) {
                ("col", 3) if flag(tag, "hidden")? => {
                    let first: u32 = number(tag, "min")?.ok_or(ParseError::Xml)?;
                    let last: u32 = number(tag, "max")?.ok_or(ParseError::Xml)?;
                    sheet
                        .hidden_cols
                        .push((first.saturating_sub(1), last.saturating_sub(1)));
                }
                ("row", 3) => {
                    let at = match number::<u32>(tag, "r")? {
                        Some(at) => at.checked_sub(1).ok_or(ParseError::Xml)?,
                        None => row.map_or(0, |row| row + 1),
                    };
                    if at >= MAX_ROWS {
                        return Err(ParseError::Limit);
                    }
                    if flag(tag, "hidden")? {
                        hide(&mut sheet.hidden_rows, at, at);
                    }
                    row = Some(at);
                    next_col = 0;
                }
                ("c", 4) => {
                    let at = match attribute(tag, "r")? {
                        Some(reference) => position(&reference)?,
                        None => (row.ok_or(ParseError::Xml)?, next_col),
                    };
                    next_col = at.1 + 1;
                    open = Some(OpenCell {
                        at,
                        kind: attribute(tag, "t")?.unwrap_or_default(),
                        style: number(tag, "s")?.unwrap_or(0),
                        ..OpenCell::default()
                    });
                }
                ("f", 5) => {
                    target = Some(("f", depth));
                    if let Some(cell) = open.as_mut() {
                        cell.formula = Some(OpenFormula {
                            kind: attribute(tag, "t")?.unwrap_or_default(),
                            area: attribute(tag, "ref")?,
                            shared: number(tag, "si")?,
                            text: String::new(),
                        });
                    }
                }
                ("v", 5) => target = Some(("v", depth)),
                ("t", 6 | 7) if open.is_some() && !phonetic => target = Some(("t", depth)),
                ("rPh", 6) => phonetic = true,
                ("tablePart", 3) => table_ids.push(relationship_id(tag)?),
                _ => {}
            },
            Xml::Text(text) => {
                if let (Some(cell), Some((part, at))) = (open.as_mut(), target) {
                    if at == depth {
                        match (part, cell.formula.as_mut()) {
                            ("f", Some(formula)) => formula.text.push_str(text),
                            ("v", _) => cell.value.push_str(text),
                            ("t", _) => cell.inline.push_str(text),
                            _ => {}
                        }
                    }
                }
            }
            Xml::End("rPh") => phonetic = false,
            Xml::End("c") if depth == 4 => {
                if let Some(cell) = open.take() {
                    let format = formats.get(cell.style).cloned().unwrap_or_default();
                    let mut output = SheetCell {
                        value: value(&cell, strings)?,
                        formula: None,
                        format_unit: format.unit,
                        masked: format.masked,
                        in_array: false,
                    };
                    if let Some(formula) = cell.formula {
                        output.formula = formula_of(formula, cell.at, &mut masters, &mut arrays)?;
                    }
                    if output.formula.is_some() || output.value != CellValue::Empty {
                        insert(sheet, total, cell.at, output)?;
                    }
                }
            }
            Xml::End(_) if target.is_some_and(|(_, at)| at == depth) => target = None,
            _ => {}
        }
        Ok(())
    })?;
    mark_arrays(sheet, &arrays);
    Ok(table_ids)
}

fn hide(blocks: &mut Vec<(u32, u32)>, first: u32, last: u32) {
    match blocks.last_mut() {
        Some(block) if block.1 + 1 == first => block.1 = last,
        _ => blocks.push((first, last)),
    }
}

fn formula_of(
    formula: OpenFormula,
    at: (u32, u32),
    masters: &mut HashMap<u32, Master>,
    arrays: &mut Vec<(Area, Option<String>)>,
) -> Result<Option<String>, ParseError> {
    match (formula.kind.as_str(), formula.shared) {
        ("shared", Some(id)) if formula.text.is_empty() => {
            let master = masters.get(&id).ok_or(ParseError::Xml)?;
            let rows = i64::from(at.0) - i64::from(master.at.0);
            let cols = i64::from(at.1) - i64::from(master.at.1);
            Ok(Some(match &master.expr {
                Some(expr) => render(&shifted(expr, rows, cols)),
                None => master.text.clone(),
            }))
        }
        ("shared", Some(id)) => {
            masters.insert(
                id,
                Master {
                    at,
                    expr: parse(&formula.text, Dialect::Excel).ok(),
                    text: formula.text.clone(),
                },
            );
            Ok(Some(formula.text))
        }
        ("dataTable", _) => {
            if let Some(reference) = &formula.area {
                arrays.push((area(reference, 0)?, None));
            }
            Ok(None)
        }
        ("array", _) => {
            if let Some(reference) = &formula.area {
                arrays.push((area(reference, 0)?, Some(formula.text.clone())));
            }
            Ok(Some(formula.text))
        }
        _ => Ok(Some(formula.text).filter(|text| !text.is_empty())),
    }
}

/// Gives every cell of an array the formula that fills it.
pub(super) fn mark_arrays(sheet: &mut Sheet, arrays: &[(Area, Option<String>)]) {
    for (area, formula) in arrays {
        let single = area.first_row == area.last_row && area.first_col == area.last_col;
        for ((_, col), cell) in sheet
            .cells
            .range_mut((area.first_row, 0)..=(area.last_row, MAX_COLS))
        {
            if (area.first_col..=area.last_col).contains(col) {
                cell.in_array = !single || formula.is_none();
                if let Some(formula) = formula {
                    cell.formula = Some(formula.clone());
                }
            }
        }
    }
}

fn read_table(xml: &[u8], sheet: usize) -> Result<NamedTable, ParseError> {
    let mut table = None;
    let mut columns = Vec::new();
    visit(xml, "table", |event, depth| {
        if let Xml::Start(tag) = event {
            match (tag.local_name().as_ref(), depth) {
                ("table", 1) => {
                    table = Some(NamedTable {
                        name: required(tag, "displayName")?,
                        area: area(&required(tag, "ref")?, sheet)?,
                        columns: Vec::new(),
                        header_rows: number(tag, "headerRowCount")?.unwrap_or(1),
                        totals_rows: number(tag, "totalsRowCount")?.unwrap_or(0),
                    });
                }
                ("tableColumn", 3) => columns.push(required(tag, "name")?.replace("_x000a_", "\n")),
                _ => {}
            }
        }
        Ok(())
    })?;
    let mut table = table.ok_or(ParseError::Xml)?;
    table.columns = columns;
    Ok(table)
}
