use std::collections::HashMap;

use quick_xml::events::BytesStart;

use super::super::archive::Archive;
use super::super::ooxml::{attribute, required, visit, Xml};
use super::super::ParseError;
use super::{insert, xlsx::mark_arrays, FormatInfo};
use crate::sheet_audit::formula::{MAX_COLS, MAX_ROWS};
use crate::sheet_audit::{
    Area, CellValue, DefinedName, Sheet, SheetCell, Workbook, WorkbookFormat,
};

const MANIFEST: &str = "META-INF/manifest.xml";

/// Styles of one part: number formats, the format of each cell style and hidden table styles.
#[derive(Default)]
struct Styles {
    formats: HashMap<String, FormatInfo>,
    cells: HashMap<String, (Option<String>, Option<String>)>,
    hidden_tables: Vec<String>,
}

impl Styles {
    fn format(&self, style: &str) -> FormatInfo {
        let mut style = Some(style);
        for _ in 0..16 {
            let Some((format, parent)) = style.and_then(|name| self.cells.get(name)) else {
                break;
            };
            if let Some(info) = format.as_ref().and_then(|name| self.formats.get(name)) {
                return info.clone();
            }
            style = parent.as_deref();
        }
        FormatInfo::default()
    }
}

pub(super) fn read(
    mut archive: Archive<'_>,
    macro_parts: Vec<String>,
) -> Result<Workbook, ParseError> {
    if archive.contains(MANIFEST) {
        let manifest = archive.part(MANIFEST)?;
        let mark = b"encryption-data";
        if manifest.windows(mark.len()).any(|part| part == mark) {
            return Err(ParseError::Unsupported("password-protected ODS".into()));
        }
    }
    let content = archive.part("content.xml")?;
    let mut styles = Styles::default();
    if archive.contains("styles.xml") {
        read_styles(&archive.part("styles.xml")?, "document-styles", &mut styles)?;
    }
    read_styles(&content, "document-content", &mut styles)?;
    let mut workbook = Workbook {
        format: WorkbookFormat::Ods,
        sheets: Vec::new(),
        names: Vec::new(),
        tables: Vec::new(),
        iterative: false,
        macro_parts,
    };
    read_content(&content, &styles, &mut workbook)?;
    Ok(workbook)
}

fn read_styles(xml: &[u8], root: &str, styles: &mut Styles) -> Result<(), ParseError> {
    let mut format: Option<(String, usize, String)> = None;
    let mut in_text = false;
    let mut table_style = None::<String>;
    visit(xml, root, |event, depth| {
        match event {
            Xml::Start(tag) => match tag.name().as_ref() {
                "number:number-style" | "number:currency-style" | "number:percentage-style" => {
                    format = Some((required(tag, "style:name")?, depth, String::new()));
                }
                "number:text" | "number:currency-symbol" => in_text = format.is_some(),
                "style:style" => {
                    let name = required(tag, "style:name")?;
                    match attribute(tag, "style:family")?.as_deref() {
                        Some("table-cell") => {
                            let format = attribute(tag, "style:data-style-name")?;
                            let parent = attribute(tag, "style:parent-style-name")?;
                            styles.cells.insert(name, (format, parent));
                        }
                        Some("table") => table_style = Some(name),
                        _ => {}
                    }
                }
                "style:table-properties" => {
                    let shown = attribute(tag, "table:display")?;
                    if let (Some(name), Some("false")) = (table_style.take(), shown.as_deref()) {
                        styles.hidden_tables.push(name);
                    }
                }
                _ => {}
            },
            Xml::Text(text) if in_text => {
                if let Some((_, _, unit)) = format.as_mut() {
                    unit.push_str(text);
                }
            }
            Xml::End(_) => {
                in_text = false;
                if format.as_ref().is_some_and(|(_, at, _)| *at == depth) {
                    if let Some((name, _, unit)) = format.take() {
                        let unit = Some(unit.trim().to_string()).filter(|unit| !unit.is_empty());
                        let info = FormatInfo {
                            unit,
                            masked: false,
                        };
                        styles.formats.insert(name, info);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    })
}

fn count(tag: &BytesStart<'_>, name: &str) -> Result<u32, ParseError> {
    attribute(tag, name)?
        .map_or(Ok(1), |value| value.trim().parse())
        .map_err(|_| ParseError::Xml)
        .map(|count: u32| count.max(1))
}

struct OpenCell {
    cell: SheetCell,
    repeat: u32,
    array: Option<(u32, u32)>,
    /// The value comes from the text of the cell.
    from_text: bool,
    error: bool,
    text: String,
    depth: usize,
}

fn open_cell(tag: &BytesStart<'_>, styles: &Styles, depth: usize) -> Result<OpenCell, ParseError> {
    let number = |name| {
        attribute(tag, name)?
            .map(|value| value.trim().parse::<f64>().map_err(|_| ParseError::Xml))
            .transpose()
    };
    let kind = attribute(tag, "office:value-type")?.unwrap_or_default();
    let stored = attribute(tag, "office:string-value")?;
    let from_text = kind == "string" && stored.is_none();
    let value = match kind.as_str() {
        "float" | "currency" | "percentage" => {
            CellValue::Number(number("office:value")?.ok_or(ParseError::Xml)?)
        }
        "boolean" => {
            CellValue::Bool(attribute(tag, "office:boolean-value")?.as_deref() == Some("true"))
        }
        "date" => CellValue::Text(required(tag, "office:date-value")?),
        "time" => CellValue::Text(required(tag, "office:time-value")?),
        "string" => CellValue::Text(stored.unwrap_or_default()),
        _ => CellValue::Empty,
    };
    let mut format = match attribute(tag, "table:style-name")? {
        Some(style) => styles.format(&style),
        None => FormatInfo::default(),
    };
    if let Some(currency) = attribute(tag, "office:currency")? {
        format.unit = Some(currency);
    } else if kind == "percentage" {
        format.unit = Some("%".into());
    }
    let array = attribute(tag, "table:number-matrix-rows-spanned")?.is_some();
    Ok(OpenCell {
        cell: SheetCell {
            value,
            formula: attribute(tag, "table:formula")?,
            format_unit: format.unit,
            masked: format.masked,
            in_array: false,
        },
        repeat: count(tag, "table:number-columns-repeated")?,
        array: if array {
            Some((
                count(tag, "table:number-matrix-rows-spanned")?,
                count(tag, "table:number-matrix-columns-spanned")?,
            ))
        } else {
            None
        },
        from_text,
        error: attribute(tag, "calcext:value-type")?.as_deref() == Some("error"),
        text: String::new(),
        depth,
    })
}

impl OpenCell {
    fn finish(mut self) -> (SheetCell, u32, Option<(u32, u32)>) {
        let text = self.text.trim_end_matches('\n');
        let shows_error = self.cell.formula.is_some()
            && (text.starts_with("Err:")
                || (text.starts_with('#') && text.ends_with(['!', '?', 'A'])));
        if self.error || (self.from_text && shows_error) {
            self.cell.value = CellValue::Error(text.to_string());
        } else if self.from_text {
            self.cell.value = CellValue::Text(text.to_string());
        }
        (self.cell, self.repeat, self.array)
    }
}

#[derive(Default)]
struct OpenSheet {
    sheet: Sheet,
    row: u32,
    row_repeat: u32,
    col: u32,
    next_column: u32,
    row_cells: Vec<(u32, SheetCell)>,
    arrays: Vec<(Area, Option<String>)>,
}

impl OpenSheet {
    fn end_cell(&mut self, open: OpenCell) -> Result<(), ParseError> {
        let (cell, repeat, array) = open.finish();
        let first = self.col;
        self.col = first.checked_add(repeat).ok_or(ParseError::Limit)?;
        let empty = cell.formula.is_none()
            && match &cell.value {
                CellValue::Empty => true,
                CellValue::Text(text) => text.is_empty(),
                _ => false,
            };
        if empty {
            return Ok(());
        }
        if self.col > MAX_COLS || self.row >= MAX_ROWS {
            return Err(ParseError::Limit);
        }
        if let Some((rows, cols)) = array {
            let area = Area {
                sheet: 0,
                first_row: self.row,
                last_row: self.row.saturating_add(rows - 1),
                first_col: first,
                last_col: first.saturating_add(cols - 1),
            };
            self.arrays.push((area, cell.formula.clone()));
        }
        for col in first..self.col {
            self.row_cells.push((col, cell.clone()));
        }
        Ok(())
    }

    fn end_row(&mut self, total: &mut usize) -> Result<(), ParseError> {
        let cells = std::mem::take(&mut self.row_cells);
        if !cells.is_empty() {
            let last = self
                .row
                .checked_add(self.row_repeat)
                .filter(|last| *last <= MAX_ROWS)
                .ok_or(ParseError::Limit)?;
            for row in self.row..last {
                for (col, cell) in &cells {
                    insert(&mut self.sheet, total, (row, *col), cell.clone())?;
                }
            }
        }
        self.row = self.row.saturating_add(self.row_repeat);
        Ok(())
    }
}

fn is_hidden(tag: &BytesStart<'_>) -> Result<bool, ParseError> {
    Ok(matches!(
        attribute(tag, "table:visibility")?.as_deref(),
        Some("collapse" | "filter")
    ))
}

fn read_content(xml: &[u8], styles: &Styles, workbook: &mut Workbook) -> Result<(), ParseError> {
    let mut total = 0;
    let mut sheet = None::<(OpenSheet, usize)>;
    let mut cell = None::<OpenCell>;
    let mut note = None;
    visit(xml, "document-content", |event, depth| {
        match event {
            Xml::Start(tag) => {
                let name = tag.name();
                match name.as_ref() {
                    "table:table" if sheet.is_none() => {
                        let style = attribute(tag, "table:style-name")?;
                        let open = OpenSheet {
                            sheet: Sheet {
                                name: attribute(tag, "table:name")?.unwrap_or_default(),
                                hidden: style
                                    .is_some_and(|style| styles.hidden_tables.contains(&style)),
                                ..Sheet::default()
                            },
                            ..OpenSheet::default()
                        };
                        sheet = Some((open, depth));
                    }
                    "table:table-column" => {
                        if let Some((open, _)) = sheet.as_mut() {
                            let first = open.next_column;
                            let columns = count(tag, "table:number-columns-repeated")?;
                            open.next_column = first.saturating_add(columns);
                            if is_hidden(tag)? {
                                open.sheet.hidden_cols.push((first, open.next_column - 1));
                            }
                        }
                    }
                    "table:table-row" => {
                        if let Some((open, _)) = sheet.as_mut() {
                            open.col = 0;
                            open.row_repeat = count(tag, "table:number-rows-repeated")?;
                            if is_hidden(tag)? {
                                let last = open.row.saturating_add(open.row_repeat - 1);
                                open.sheet.hidden_rows.push((open.row, last));
                            }
                        }
                    }
                    "table:table-cell" | "table:covered-table-cell"
                        if sheet.is_some() && cell.is_none() =>
                    {
                        cell = Some(open_cell(tag, styles, depth)?);
                    }
                    "office:annotation" if note.is_none() => note = Some(depth),
                    "text:s" if note.is_none() => {
                        if let Some(open) = cell.as_mut() {
                            let spaces = count(tag, "text:c")?.min(1_024) as usize;
                            open.text.push_str(&" ".repeat(spaces));
                        }
                    }
                    "table:named-range" => {
                        let formula = required(tag, "table:cell-range-address")?;
                        workbook.names.push(DefinedName {
                            name: required(tag, "table:name")?,
                            sheet: sheet.is_some().then_some(workbook.sheets.len()),
                            formula: format!("[{formula}]"),
                        });
                    }
                    "table:named-expression" => workbook.names.push(DefinedName {
                        name: required(tag, "table:name")?,
                        sheet: sheet.is_some().then_some(workbook.sheets.len()),
                        formula: required(tag, "table:expression")?,
                    }),
                    "table:iteration" => {
                        workbook.iterative =
                            attribute(tag, "table:status")?.as_deref() == Some("enable");
                    }
                    _ => {}
                }
            }
            Xml::Text(text) if note.is_none() => {
                if let Some(open) = cell.as_mut().filter(|open| depth > open.depth) {
                    open.text.push_str(text);
                }
            }
            Xml::End(name) => {
                if note == Some(depth) {
                    note = None;
                } else if name == "p" && note.is_none() {
                    if let Some(open) = cell.as_mut() {
                        open.text.push('\n');
                    }
                }
                if let Some(open) = cell.take_if(|open| open.depth == depth) {
                    if let Some((sheet, _)) = sheet.as_mut() {
                        sheet.end_cell(open)?;
                    }
                }
                if name == "table-row" && cell.is_none() {
                    if let Some((open, _)) = sheet.as_mut() {
                        open.end_row(&mut total)?;
                    }
                }
                if let Some((mut open, _)) = sheet.take_if(|(_, at)| *at == depth) {
                    mark_arrays(&mut open.sheet, &open.arrays);
                    workbook.sheets.push(open.sheet);
                }
            }
            _ => {}
        }
        Ok(())
    })
}
