use lattice_base::pytext::days_from_civil;
use lattice_graph_store::graph_write::clock::civil_from_days;

use super::ooxml::{attribute, relationship_id, required, visit, Package, Xml};
use super::tables::{self, TableSink};
use super::{ParseError, TextOutput};
use crate::doc_ir::Cell as TableCell;

const MAX_ROWS: usize = 1_048_576;
const MAX_COLUMNS: usize = 16_384;
const MAX_CELLS: usize = 2_000_000;

#[derive(Clone, Copy, Default)]
enum NumberFormat {
    #[default]
    Number,
    Date,
    Time,
    DateTime,
    Duration,
}

pub(super) fn read(
    bytes: &[u8],
    output: &mut TextOutput,
    mut tables: Option<&mut TableSink>,
) -> Result<usize, ParseError> {
    let mut package = Package::open(bytes)?;
    let parts = package.relationships("")?;
    let workbook = parts
        .values()
        .find(|rel| rel.relation_type.ends_with("/officeDocument"))
        .ok_or(ParseError::Xml)?;
    let relations = package.relationships(&workbook.path)?;
    let xml = package.part(&workbook.path)?;
    let mut sheets = Vec::new();
    let mut date1904 = false;
    visit(&xml, "workbook", |event, depth| {
        if let Xml::Start(tag) = event {
            match tag.local_name().as_ref() {
                "workbookPr" if depth == 2 => {
                    date1904 = matches!(attribute(tag, "date1904")?.as_deref(), Some("1" | "true"));
                }
                "sheet" if depth == 3 => {
                    sheets.push((required(tag, "name")?, relationship_id(tag)?));
                }
                _ => {}
            }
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
    let styles = related("/styles")
        .map(|rel| package.part(&rel.path).and_then(|xml| number_formats(&xml)))
        .transpose()?
        .unwrap_or_default();

    let mut count = 0;
    for (name, id) in sheets {
        let part = relations.get(&id).ok_or(ParseError::Xml)?;
        if !part.relation_type.ends_with("/worksheet") {
            continue;
        }
        if count != 0 {
            output.push("\n");
        }
        output.push(&format!("[Sheet: {name}]"));
        let xml = package.part(&part.path)?;
        let sheet = tables.as_deref_mut().map(|sink| (name.as_str(), sink));
        read_sheet(&xml, output, &strings, &styles, date1904, sheet)?;
        count += 1;
    }
    Ok(count)
}

pub(super) fn shared_strings(xml: &[u8]) -> Result<Vec<String>, ParseError> {
    let mut strings = Vec::new();
    let mut text_depth = None;
    let mut in_run = false;
    visit(xml, "sst", |event, depth| {
        match event {
            Xml::Start(tag) => match (tag.local_name().as_ref(), depth) {
                ("si", 2) => {
                    if strings.len() == MAX_CELLS {
                        return Err(ParseError::Limit);
                    }
                    strings.push(String::new());
                }
                ("r", 3) => in_run = true,
                ("t", 3) => text_depth = Some(depth),
                ("t", 4) if in_run => text_depth = Some(depth),
                _ => {}
            },
            Xml::Text(text) if text_depth == Some(depth) => {
                strings.last_mut().ok_or(ParseError::Xml)?.push_str(text)
            }
            Xml::End("r") if depth == 3 => in_run = false,
            Xml::End(_) if text_depth == Some(depth) => text_depth = None,
            _ => {}
        }
        Ok(())
    })?;
    Ok(strings)
}

fn number_formats(xml: &[u8]) -> Result<Vec<NumberFormat>, ParseError> {
    let mut custom = std::collections::HashMap::new();
    let mut styles = Vec::new();
    let mut cell_styles = false;
    visit(xml, "styleSheet", |event, depth| {
        match event {
            Xml::Start(tag) => match (tag.local_name().as_ref(), depth) {
                ("cellXfs", 2) => cell_styles = true,
                ("numFmt", 3) => {
                    let id = required(tag, "numFmtId")?
                        .parse::<u32>()
                        .map_err(|_| ParseError::Xml)?;
                    let code = required(tag, "formatCode")?;
                    custom.insert(id, format_from_code(&code));
                }
                ("xf", 3) if cell_styles => {
                    styles.push(
                        attribute(tag, "numFmtId")?
                            .map_or(Ok(0), |id| id.parse::<u32>())
                            .map_err(|_| ParseError::Xml)?,
                    );
                }
                _ => {}
            },
            Xml::End("cellXfs") if depth == 2 => cell_styles = false,
            _ => {}
        }
        Ok(())
    })?;
    Ok(styles
        .into_iter()
        .map(|id| {
            custom.get(&id).copied().unwrap_or(match id {
                14..=17 | 27..=31 | 34..=36 | 50..=58 => NumberFormat::Date,
                18..=21 | 32..=33 | 45 | 47 => NumberFormat::Time,
                22 => NumberFormat::DateTime,
                46 => NumberFormat::Duration,
                _ => NumberFormat::Number,
            })
        })
        .collect())
}

fn format_from_code(code: &str) -> NumberFormat {
    let mut quoted = false;
    let mut chars = code.chars();
    let mut date = false;
    let mut time = false;
    let mut month = false;
    while let Some(ch) = chars.next() {
        match ch.to_ascii_lowercase() {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '\\' | '_' | '*' => {
                chars.next();
            }
            ';' => break,
            '[' => {
                let bracket: String = chars.by_ref().take_while(|&ch| ch != ']').collect();
                if matches!(
                    bracket.to_ascii_lowercase().as_str(),
                    "h" | "hh" | "m" | "mm" | "s" | "ss"
                ) {
                    return NumberFormat::Duration;
                }
            }
            'y' | 'd' => date = true,
            'h' | 's' => time = true,
            'm' => month = true,
            _ => {}
        }
    }
    match (date || (month && !time), time) {
        (true, true) => NumberFormat::DateTime,
        (true, false) => NumberFormat::Date,
        (false, true) => NumberFormat::Time,
        _ => NumberFormat::Number,
    }
}

#[derive(Default)]
struct Cell {
    row: usize,
    column: usize,
    kind: String,
    style: usize,
    value: String,
    inline: String,
}

fn read_sheet(
    xml: &[u8],
    output: &mut TextOutput,
    strings: &[String],
    styles: &[NumberFormat],
    date1904: bool,
    table: Option<(&str, &mut TableSink)>,
) -> Result<(), ParseError> {
    let mut merges = Vec::new();
    let mut sheet_data = false;
    let mut row = 0;
    let mut column = 0;
    let mut active = None::<Cell>;
    let mut value_depth = None;
    let mut inline_depth = None;
    let mut inline_run = false;
    let mut cells = Vec::new();
    let mut width = 0;
    visit(xml, "worksheet", |event, depth| {
        match event {
            Xml::Start(tag) => match (tag.local_name().as_ref(), depth) {
                ("sheetData", 2) => sheet_data = true,
                ("mergeCell", 3) if table.is_some() => merges.push(attribute(tag, "ref")?),
                ("row", 3) if sheet_data => {
                    row = attribute(tag, "r")?
                        .map_or(Ok(row + 1), |value| value.parse())
                        .map_err(|_| ParseError::Xml)?;
                    column = 0;
                }
                ("c", 4) if sheet_data => {
                    let (cell_row, cell_column) = match attribute(tag, "r")? {
                        Some(reference) => coordinates(&reference)?,
                        None => (row, column + 1),
                    };
                    column = cell_column;
                    if !(1..=MAX_ROWS).contains(&cell_row)
                        || !(1..=MAX_COLUMNS).contains(&cell_column)
                    {
                        return Err(ParseError::Limit);
                    }
                    active = Some(Cell {
                        row: cell_row,
                        column: cell_column,
                        kind: attribute(tag, "t")?.unwrap_or_default(),
                        style: attribute(tag, "s")?
                            .map_or(Ok(0), |value| value.parse())
                            .map_err(|_| ParseError::Xml)?,
                        ..Cell::default()
                    });
                }
                ("v", 5) => value_depth = Some(depth),
                ("r", 6) => inline_run = true,
                ("t", 6) => inline_depth = Some(depth),
                ("t", 7) if inline_run => inline_depth = Some(depth),
                _ => {}
            },
            Xml::Text(text) => {
                if let Some(cell) = active.as_mut() {
                    if value_depth == Some(depth) {
                        cell.value.push_str(text);
                    }
                    if inline_depth == Some(depth) {
                        cell.inline.push_str(text);
                    }
                }
            }
            Xml::End("r") if depth == 6 => inline_run = false,
            Xml::End("v") if depth == 5 => value_depth = None,
            Xml::End("t") if inline_depth == Some(depth) => inline_depth = None,
            Xml::End("sheetData") if depth == 2 => sheet_data = false,
            Xml::End("c") if depth == 4 => {
                if let Some(cell) = active.take() {
                    if cells.len() == MAX_CELLS {
                        return Err(ParseError::Limit);
                    }
                    width = width.max(cell.column);
                    cells.push(cell);
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    cells.sort_unstable_by_key(|cell| (cell.row, cell.column));
    if cells
        .windows(2)
        .any(|pair| (pair[0].row, pair[0].column) == (pair[1].row, pair[1].column))
    {
        return Err(ParseError::Xml);
    }
    if let Some((name, sink)) = table {
        let mut texts = Vec::new();
        for cell in &cells {
            let mut text = output.sub_buffer();
            display_cell(cell, strings, styles, date1904, &mut text)?;
            if !text.content.is_empty() {
                let (row, column) = (cell.row as u32 - 1, cell.column as u32 - 1);
                texts.push(TableCell::new(row, column, text.content));
            }
        }
        tables::xlsx::collect(name, texts, &merges, sink);
    }
    let mut row = 0;
    let mut column = width;
    let blank = "\t".repeat(width.saturating_sub(1)) + "\n";
    for cell in cells {
        if cell.row != row {
            output.repeat("\t", width - column);
            output.push("\n");
            output.repeat(&blank, cell.row - row - 1);
            row = cell.row;
            column = 1;
        }
        output.repeat("\t", cell.column - column);
        column = cell.column;
        display_cell(&cell, strings, styles, date1904, output)?;
    }
    output.repeat("\t", width - column);
    Ok(())
}

pub(super) fn coordinates(reference: &str) -> Result<(usize, usize), ParseError> {
    let split = reference.bytes().take_while(u8::is_ascii_uppercase).count();
    if !(1..=3).contains(&split) {
        return Err(ParseError::Xml);
    }
    let column = reference[..split]
        .bytes()
        .fold(0, |index, ch| index * 26 + usize::from(ch - b'A' + 1));
    let row = reference[split..].parse().map_err(|_| ParseError::Xml)?;
    Ok((row, column))
}

fn display_cell(
    cell: &Cell,
    strings: &[String],
    styles: &[NumberFormat],
    date1904: bool,
    output: &mut TextOutput,
) -> Result<(), ParseError> {
    let value = cell.value.as_str();
    match cell.kind.as_str() {
        "inlineStr" => output.push(&cell.inline),
        _ if value.is_empty() => {}
        "s" => {
            let index: usize = value.parse().map_err(|_| ParseError::Xml)?;
            output.push(strings.get(index).ok_or(ParseError::Xml)?);
        }
        "b" => output.push(match value {
            "0" => "False",
            "1" => "True",
            _ => return Err(ParseError::Xml),
        }),
        "str" | "e" | "d" => output.push(value),
        "n" | "" => {
            let style = styles.get(cell.style).copied().unwrap_or_default();
            if matches!(style, NumberFormat::Number) && value.parse::<i64>().is_ok() {
                output.push(value);
            } else {
                let number: f64 = value.parse().map_err(|_| ParseError::Xml)?;
                if !number.is_finite() {
                    return Err(ParseError::Xml);
                }
                output.push(&match style {
                    NumberFormat::Number => format!("{number:?}"),
                    _ => format_serial(number, style, date1904)?,
                });
            }
        }
        _ => return Err(ParseError::Xml),
    }
    Ok(())
}

fn format_serial(value: f64, format: NumberFormat, date1904: bool) -> Result<String, ParseError> {
    if !(-4_000_000.0..4_000_000.0).contains(&value) {
        return Err(ParseError::Xml);
    }
    let milliseconds = (value * 86_400_000.0).round_ties_even() as i64;
    let days = milliseconds.div_euclid(86_400_000);
    let remaining = milliseconds.rem_euclid(86_400_000);
    let (hour, minute, second, fraction) = (
        remaining / 3_600_000,
        remaining / 60_000 % 60,
        remaining / 1_000 % 60,
        remaining % 1_000,
    );
    let mut time = format!("{hour:02}:{minute:02}:{second:02}");
    if fraction != 0 {
        time.push_str(&format!(".{fraction:03}"));
    }
    if matches!(format, NumberFormat::Duration) {
        return Ok(if days == 0 {
            time
        } else {
            format!(
                "{days} day{}, {time}",
                if days == 1 || days == -1 { "" } else { "s" }
            )
        });
    }
    if matches!(format, NumberFormat::Time) && days == 0 || (0.0..1.0).contains(&value) {
        return Ok(time);
    }
    let base = if date1904 {
        days_from_civil(1904, 1, 1)
    } else {
        days_from_civil(1899, 12, 30)
    };
    let leap_adjustment = i64::from(!date1904 && value > 0.0 && value < 60.0);
    let (year, month, day) = civil_from_days(base + days + leap_adjustment);
    Ok(format!("{year:04}-{month:02}-{day:02}T{time}"))
}
