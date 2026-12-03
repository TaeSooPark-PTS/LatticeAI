use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::office::{package, relationships, xml_text, REL};
use crate::{Cell, RenderError, Result};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const MAX_ROWS: usize = 1_048_576;
pub const MAX_COLUMNS: usize = 16_384;
pub const MAX_SHEETS: usize = 255;
pub const MAX_FIXED_PLACES: u8 = 10;
pub const EVIDENCE_SHEET: &str = "Evidence";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<Cell>>,
}

impl Sheet {
    pub fn new(name: impl Into<String>, rows: Vec<Vec<Cell>>) -> Self {
        Self {
            name: name.into(),
            rows,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRow {
    pub cell: String,
    pub source: String,
    #[serde(default)]
    pub quote: String,
    #[serde(default)]
    pub formula: String,
}

pub fn evidence_sheet(rows: &[EvidenceRow]) -> Sheet {
    let mut table = vec![vec![
        Cell::Text("Cell".into()),
        Cell::Text("Source".into()),
        Cell::Text("Quote".into()),
        Cell::Text("Formula".into()),
    ]];
    for row in rows {
        table.push(vec![
            Cell::Text(row.cell.clone()),
            Cell::Text(row.source.clone()),
            Cell::Text(row.quote.clone()),
            Cell::Text(row.formula.clone()),
        ]);
    }
    Sheet::new(EVIDENCE_SHEET, table)
}

pub fn sheet_name(name: &str) -> String {
    let mut units = 0;
    let name: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .take_while(|c| {
            units += c.len_utf16();
            units <= 31
        })
        .collect();
    let name = name.trim_matches(|c: char| c == '\'' || c.is_whitespace());
    if name.is_empty() || name.eq_ignore_ascii_case("history") {
        "Sheet1".into()
    } else {
        name.into()
    }
}

fn unique_names(sheets: &[(&str, &[Vec<Cell>])]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut names = Vec::with_capacity(sheets.len());
    for (name, _) in sheets {
        let base = sheet_name(name);
        let mut candidate = base.clone();
        let mut counter = 2;
        while !seen.insert(candidate.to_lowercase()) {
            let suffix = format!(" ({counter})");
            let room = 31usize.saturating_sub(suffix.encode_utf16().count());
            let mut units = 0;
            let stem: String = base
                .chars()
                .take_while(|c| {
                    units += c.len_utf16();
                    units <= room
                })
                .collect();
            candidate = format!("{stem}{suffix}");
            counter += 1;
        }
        names.push(candidate);
    }
    names
}

pub fn column_name(mut index: usize) -> String {
    let mut letters = Vec::new();
    loop {
        letters.push((b'A' + (index % 26) as u8) as char);
        if index < 26 {
            return letters.into_iter().rev().collect();
        }
        index = index / 26 - 1;
    }
}

pub fn fixed_places(value: &str) -> Option<u8> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (digits, ""),
    };
    let valid = !whole.is_empty()
        && whole.chars().all(|c| c.is_ascii_digit())
        && fraction.chars().all(|c| c.is_ascii_digit())
        && !(digits.contains('.') && fraction.is_empty());
    let places = u8::try_from(fraction.len()).ok()?;
    (valid && places <= MAX_FIXED_PLACES).then_some(places)
}

struct Strings {
    xml: String,
    ids: HashMap<String, usize>,
    count: usize,
}

impl Strings {
    fn id(&mut self, value: &str) -> usize {
        self.count += 1;
        if let Some(id) = self.ids.get(value) {
            return *id;
        }
        let id = self.ids.len();
        self.xml.push_str(&format!(
            r#"<si><t xml:space="preserve">{}</t></si>"#,
            xml_text(value)
        ));
        self.ids.insert(value.to_string(), id);
        id
    }
}

fn style_for(places: u8) -> usize {
    usize::from(places) + 1
}

fn styles() -> String {
    let mut formats = String::new();
    let mut xfs = String::from(r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#);
    for places in 0..=MAX_FIXED_PLACES {
        let id = 164 + u32::from(places);
        let code = if places == 0 {
            "#,##0".to_string()
        } else {
            format!("#,##0.{}", "0".repeat(usize::from(places)))
        };
        formats.push_str(&format!(r#"<numFmt numFmtId="{id}" formatCode="{code}"/>"#));
        xfs.push_str(&format!(
            r#"<xf numFmtId="{id}" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>"#
        ));
    }
    format!(
        r#"<styleSheet xmlns="{NS}"><numFmts count="{}">{formats}</numFmts><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="{}">{xfs}</cellXfs></styleSheet>"#,
        u32::from(MAX_FIXED_PLACES) + 1,
        u32::from(MAX_FIXED_PLACES) + 2
    )
}

fn worksheet(rows: &[Vec<Cell>], strings: &mut Strings) -> Result<String> {
    if rows.len() > MAX_ROWS || rows.iter().any(|row| row.len() > MAX_COLUMNS) {
        return Err(RenderError::InvalidInput(
            "worksheet dimensions exceed Excel limits".into(),
        ));
    }
    let mut sheet = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
    for (index, row) in rows.iter().enumerate() {
        let row_number = index + 1;
        sheet.push_str(&format!(r#"<row r="{row_number}">"#));
        for (column, cell) in row.iter().enumerate() {
            let address = format!("{}{row_number}", column_name(column));
            match cell {
                Cell::Empty => sheet.push_str(&format!(r#"<c r="{address}"/>"#)),
                Cell::Number(number) if number.is_finite() => {
                    sheet.push_str(&format!(r#"<c r="{address}"><v>{number}</v></c>"#));
                }
                Cell::Number(_) => {
                    return Err(RenderError::InvalidInput(
                        "worksheet numbers must be finite".into(),
                    ))
                }
                Cell::Fixed { fixed } => {
                    let places = fixed_places(fixed).ok_or_else(|| {
                        RenderError::InvalidInput(format!(
                            "fixed-point cell `{fixed}` must be a plain decimal with at most {MAX_FIXED_PLACES} places"
                        ))
                    })?;
                    sheet.push_str(&format!(
                        r#"<c r="{address}" s="{}"><v>{fixed}</v></c>"#,
                        style_for(places)
                    ));
                }
                Cell::Text(value) => {
                    let id = strings.id(value);
                    sheet.push_str(&format!(r#"<c r="{address}" t="s"><v>{id}</v></c>"#));
                }
            }
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");
    Ok(sheet)
}

pub fn render_workbook(sheets: &[Sheet]) -> Result<Vec<u8>> {
    let refs: Vec<(&str, &[Vec<Cell>])> = sheets
        .iter()
        .map(|sheet| (sheet.name.as_str(), sheet.rows.as_slice()))
        .collect();
    render_sheets(&refs)
}

fn render_sheets(sheets: &[(&str, &[Vec<Cell>])]) -> Result<Vec<u8>> {
    if sheets.is_empty() || sheets.len() > MAX_SHEETS {
        return Err(RenderError::InvalidInput(format!(
            "a workbook needs between 1 and {MAX_SHEETS} sheets"
        )));
    }
    let names = unique_names(sheets);
    let mut strings = Strings {
        xml: String::new(),
        ids: HashMap::new(),
        count: 0,
    };
    let mut parts = Vec::with_capacity(sheets.len() + 4);
    let mut entries = String::new();
    let mut rels: Vec<(String, String)> = Vec::with_capacity(sheets.len() + 2);
    for (index, ((_, rows), name)) in sheets.iter().zip(&names).enumerate() {
        let number = index + 1;
        let xml = worksheet(rows, &mut strings)?;
        parts.push((
            format!("xl/worksheets/sheet{number}.xml"),
            xml,
            Some("spreadsheetml.worksheet"),
        ));
        entries.push_str(&format!(
            r#"<sheet name="{}" sheetId="{number}" r:id="rId{number}"/>"#,
            xml_text(name)
        ));
        rels.push((
            "worksheet".to_string(),
            format!("worksheets/sheet{number}.xml"),
        ));
    }
    rels.push(("sharedStrings".to_string(), "sharedStrings.xml".to_string()));
    rels.push(("styles".to_string(), "styles.xml".to_string()));
    let shared = format!(
        r#"<sst xmlns="{NS}" count="{}" uniqueCount="{}">{}</sst>"#,
        strings.count,
        strings.ids.len(),
        strings.xml
    );
    let workbook =
        format!(r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets>{entries}</sheets></workbook>"#);
    let rel_refs: Vec<(&str, &str)> = rels
        .iter()
        .map(|(kind, target)| (kind.as_str(), target.as_str()))
        .collect();
    let mut all = vec![(
        "xl/workbook.xml".to_string(),
        workbook,
        Some("spreadsheetml.sheet.main"),
    )];
    all.extend(parts);
    all.push((
        "xl/sharedStrings.xml".into(),
        shared,
        Some("spreadsheetml.sharedStrings"),
    ));
    all.push((
        "xl/styles.xml".into(),
        styles(),
        Some("spreadsheetml.styles"),
    ));
    all.push((
        "xl/_rels/workbook.xml.rels".into(),
        relationships(&rel_refs),
        None,
    ));
    package("xl/workbook.xml", all)
}

pub fn render_xlsx(name: &str, rows: &[Vec<Cell>]) -> Result<Vec<u8>> {
    render_sheets(&[(name, rows)])
}
