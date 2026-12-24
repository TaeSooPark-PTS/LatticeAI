use std::collections::HashMap;
use std::ops::Range;

use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Deserialize;

use super::super::ooxml::{attribute, relationship_id, visit, Package, Xml};
use super::super::rewrite;
use super::super::xlsx::coordinates;
use super::super::ParseError;
use super::read_workbook;
use crate::sheet_audit::formula::{column_name, parse, Dialect, MAX_COLS, MAX_ROWS};
use crate::sheet_audit::{CellValue, Sheet, SheetCell};

const MAX_CHANGES: usize = 200;
const HIGHLIGHT: &str = "FFFFEB9C";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum SheetChangeKind {
    /// Gives an empty column a name in the header row.
    #[serde(rename = "column", alias = "Column")]
    Column,
    #[serde(rename = "formula", alias = "Formula")]
    Formula,
    /// Colours cells for which a condition is true.
    #[serde(rename = "conditional_format", alias = "ConditionalFormat")]
    ConditionalFormat,
    /// Refuses input for which a condition is false.
    #[serde(rename = "validation", alias = "Validation")]
    Validation,
}

/// One change to the first visible sheet of a workbook.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SheetChange {
    #[serde(alias = "change")]
    pub kind: SheetChangeKind,
    /// A column such as `C`, a cell such as `C2` or a range such as `C2:C9`.
    pub target: String,
    pub value: String,
    #[serde(default)]
    pub condition: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SheetEditError {
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error("only .xlsx and .xlsm workbooks can be changed")]
    Format,
    #[error("the workbook has no visible sheet")]
    NoSheet,
    #[error("a change set holds between 1 and {MAX_CHANGES} changes")]
    Count,
    #[error("`{0}` is no place that this change can go to")]
    Target(String),
    #[error("`{0}` is no formula")]
    Formula(String),
    #[error("`{0}` is no colour")]
    Colour(String),
    #[error("column {0} is not empty")]
    ColumnInUse(String),
    #[error("{0} belongs to an array, a shared formula or a merged cell")]
    Bound(String),
    #[error("the changed workbook does not hold the new formula in {0}")]
    Lost(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedWorkbook {
    pub bytes: Vec<u8>,
    /// What a reviewer reads: a place, the old content and the new one.
    pub diff: Vec<String>,
}

type Edited<T> = Result<T, SheetEditError>;

/// Rows and columns counted from zero, with both ends included.
#[derive(Debug, Clone, Copy)]
struct Place {
    rows: (u32, u32),
    cols: (u32, u32),
}

impl Place {
    fn written(self) -> String {
        let name = |row: u32, col: u32| format!("{}{}", column_name(col), row + 1);
        let first = name(self.rows.0, self.cols.0);
        let last = name(self.rows.1, self.cols.1);
        if first == last {
            first
        } else {
            format!("{first}:{last}")
        }
    }
}

fn cell_place(text: &str) -> Option<(u32, u32)> {
    let (row, col) = coordinates(text).ok()?;
    let (row, col) = (u32::try_from(row).ok()?, u32::try_from(col).ok()?);
    ((1..=MAX_ROWS).contains(&row) && (1..=MAX_COLS).contains(&col)).then(|| (row - 1, col - 1))
}

fn place(target: &str) -> Edited<Place> {
    let refused = || SheetEditError::Target(target.to_owned());
    let upper = target.trim().to_ascii_uppercase();
    if !upper.is_empty() && upper.bytes().all(|letter| letter.is_ascii_uppercase()) {
        let (_, col) = cell_place(&format!("{upper}1")).ok_or_else(refused)?;
        return Ok(Place {
            rows: (0, MAX_ROWS - 1),
            cols: (col, col),
        });
    }
    let (first, last) = upper.split_once(':').unwrap_or((&upper, &upper));
    let first = cell_place(first).ok_or_else(refused)?;
    let last = cell_place(last).ok_or_else(refused)?;
    Ok(Place {
        rows: (first.0.min(last.0), first.0.max(last.0)),
        cols: (first.1.min(last.1), first.1.max(last.1)),
    })
}

fn escape(text: &str) -> String {
    quick_xml::escape::escape(text).into_owned()
}

fn formula(text: &str) -> Edited<String> {
    let bare = text.trim().trim_start_matches('=').trim();
    parse(bare, Dialect::Excel).map_err(|_| SheetEditError::Formula(text.to_owned()))?;
    Ok(bare.to_owned())
}

fn colour(text: &str) -> Edited<String> {
    let known = match text.trim().to_lowercase().as_str() {
        "red" | "빨강" | "빨간색" => "FFFFC7CE",
        "yellow" | "노랑" | "노란색" => HIGHLIGHT,
        "green" | "초록" | "초록색" | "녹색" => "FFC6EFCE",
        "blue" | "파랑" | "파란색" => "FFBDD7EE",
        "orange" | "주황" | "주황색" => "FFF8CBAD",
        "gray" | "grey" | "회색" => "FFD9D9D9",
        other => {
            let code = other.trim_start_matches('#');
            if code.len() != 6 || !code.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                return Err(SheetEditError::Colour(text.to_owned()));
            }
            return Ok(format!("FF{}", code.to_ascii_uppercase()));
        }
    };
    Ok(known.to_owned())
}

/// An element with the place of its first tag and of everything up to the end of its last one.
#[derive(Debug, Clone)]
struct Element {
    name: String,
    whole: Range<usize>,
    head: Range<usize>,
    closed: bool,
    depth: usize,
    attributes: HashMap<String, String>,
}

impl Element {
    fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }

    fn prefix(&self) -> &str {
        self.name
            .rsplit_once(':')
            .map_or("", |(prefix, _)| &self.name[..=prefix.len()])
    }
}

/// Every element of a part in document order.
fn elements(xml: &str) -> Result<Vec<Element>, ParseError> {
    let mut reader = Reader::from_str(xml);
    let at = |reader: &Reader<&[u8]>| {
        usize::try_from(reader.buffer_position()).map_err(|_| ParseError::Limit)
    };
    let mut found: Vec<Element> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    loop {
        let start = at(&reader)?;
        let event = reader.read_event().map_err(|_| ParseError::Xml)?;
        let end = at(&reader)?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                let mut attributes = HashMap::new();
                for one in tag.attributes() {
                    let key = one.map_err(|_| ParseError::Xml)?.key;
                    let key = key.as_ref().to_owned();
                    let value = attribute(tag, &key)?.unwrap_or_default();
                    attributes.insert(key, value);
                }
                let closed = matches!(event, Event::Empty(_));
                if !closed {
                    open.push(found.len());
                }
                found.push(Element {
                    name: tag.name().as_ref().to_owned(),
                    whole: start..end,
                    head: start..end,
                    closed,
                    depth: open.len() + usize::from(closed),
                    attributes,
                });
            }
            Event::End(_) => {
                let index = open.pop().ok_or(ParseError::Xml)?;
                found[index].whole.end = end;
            }
            Event::Eof => return Ok(found),
            _ => {}
        }
    }
}

/// Puts text inside an element, before its end tag.
fn append(xml: &mut String, element: &Element, text: &str) {
    if element.closed {
        let head = xml[element.head.clone()].trim_end_matches("/>").trim_end();
        let opened = format!("{head}>{text}</{}>", element.name);
        xml.replace_range(element.whole.clone(), &opened);
    } else {
        let inside = xml[element.whole.clone()].rfind("</").unwrap_or(0);
        xml.insert_str(element.whole.start + inside, text);
    }
}

fn set_attribute(xml: &mut String, element: &Element, name: &str, value: &str) {
    let head = &xml[element.head.clone()];
    let mut written = format!("<{}", element.name);
    let mut attributes: Vec<(&String, &String)> = element.attributes.iter().collect();
    attributes.sort_by_key(|(key, _)| head.find(&format!("{key}=")));
    for (key, old) in attributes.into_iter().filter(|(key, _)| *key != name) {
        written.push_str(&format!(r#" {key}="{}""#, escape(old)));
    }
    written.push_str(&format!(r#" {name}="{}""#, escape(value)));
    written.push_str(if element.closed { "/>" } else { ">" });
    xml.replace_range(element.head.clone(), &written);
}

/// The place after the last of the children that the format wants before a new one.
fn after(all: &[Element], before: &[&str]) -> Result<usize, ParseError> {
    let root = all.first().ok_or(ParseError::Xml)?;
    Ok(all
        .iter()
        .filter(|one| one.depth == 2 && before.contains(&one.local()))
        .map(|one| one.whole.end)
        .max()
        .unwrap_or(root.head.end))
}

fn number(element: &Element, name: &str) -> Option<u32> {
    element.attributes.get(name)?.parse().ok()
}

/// A cell and where its row and column are, also when the file leaves them out.
struct Located {
    row: u32,
    col: u32,
    element: Element,
}

#[derive(Default)]
struct Grid {
    rows: Vec<(u32, Element)>,
    cells: Vec<Located>,
}

fn grid(all: &[Element]) -> Result<Grid, ParseError> {
    let mut grid = Grid::default();
    let (mut row, mut col) = (0, 0);
    for element in all {
        match (element.local(), element.depth) {
            ("row", 3) => {
                row = number(element, "r")
                    .filter(|row| *row > 0)
                    .unwrap_or(row + 1);
                col = 0;
                grid.rows.push((row - 1, element.clone()));
            }
            ("c", 4) => {
                col = match element.attributes.get("r") {
                    Some(name) => cell_place(name).ok_or(ParseError::Xml)?.1 + 1,
                    None => col + 1,
                };
                grid.cells.push(Located {
                    row: row.checked_sub(1).ok_or(ParseError::Xml)?,
                    col: col - 1,
                    element: element.clone(),
                });
            }
            _ => {}
        }
    }
    Ok(grid)
}

/// Writes one cell. The style of a cell that is there stays.
fn put_cell(xml: &mut String, at: (u32, u32), kind: &str, inside: &str) -> Edited<()> {
    let name = format!("{}{}", column_name(at.1), at.0 + 1);
    let all = elements(xml)?;
    let bound = || SheetEditError::Bound(name.clone());
    for merged in all.iter().filter(|one| one.local() == "mergeCell") {
        let area = place(merged.attributes.get("ref").map_or("", String::as_str))?;
        let inside = (area.rows.0..=area.rows.1).contains(&at.0)
            && (area.cols.0..=area.cols.1).contains(&at.1);
        if inside && at != (area.rows.0, area.cols.0) {
            return Err(bound());
        }
    }
    let data = all
        .iter()
        .find(|one| one.local() == "sheetData" && one.depth == 2)
        .ok_or(ParseError::Xml)?;
    let prefix = data.prefix().to_owned();
    let Grid { rows, cells } = grid(&all)?;
    let known = cells.iter().find(|cell| (cell.row, cell.col) == at);
    if let Some(known) = known {
        let whole = &known.element.whole;
        let shares = all.iter().any(|one| {
            one.local() == "f"
                && whole.contains(&one.head.start)
                && one.attributes.contains_key("ref")
        });
        if shares {
            return Err(bound());
        }
    }
    let style = known
        .and_then(|cell| cell.element.attributes.get("s"))
        .map_or_else(String::new, |style| format!(r#" s="{}""#, escape(style)));
    let cell = format!(r#"<{prefix}c r="{name}"{style}{kind}>{inside}</{prefix}c>"#);
    if let Some(known) = known {
        xml.replace_range(known.element.whole.clone(), &cell);
        return Ok(());
    }
    if let Some((_, row)) = rows.iter().find(|(row, _)| *row == at.0) {
        let next = cells.iter().find(|one| one.row == at.0 && one.col > at.1);
        match next {
            Some(next) => xml.insert_str(next.element.whole.start, &cell),
            None => append(xml, row, &cell),
        }
        return Ok(());
    }
    let row = format!(r#"<{prefix}row r="{}">{cell}</{prefix}row>"#, at.0 + 1);
    match rows.iter().find(|(known, _)| *known > at.0) {
        Some((_, next)) => xml.insert_str(next.whole.start, &row),
        None => append(xml, data, &row),
    }
    Ok(())
}

const BEFORE_FORMATS: &[&str] = &[
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
];

fn put_format(xml: &mut String, area: &str, condition: &str, style: u32) -> Result<(), ParseError> {
    let all = elements(xml)?;
    let prefix = all.first().map_or("", Element::prefix).to_owned();
    let priority = all
        .iter()
        .filter(|one| one.local() == "cfRule")
        .filter_map(|one| number(one, "priority"))
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let rule = format!(
        r#"<{prefix}conditionalFormatting sqref="{area}"><{prefix}cfRule type="expression" dxfId="{style}" priority="{priority}"><{prefix}formula>{}</{prefix}formula></{prefix}cfRule></{prefix}conditionalFormatting>"#,
        escape(condition)
    );
    xml.insert_str(after(&all, BEFORE_FORMATS)?, &rule);
    Ok(())
}

fn put_validation(xml: &mut String, area: &str, condition: &str) -> Result<(), ParseError> {
    let all = elements(xml)?;
    let prefix = all.first().map_or("", Element::prefix).to_owned();
    let rule = format!(
        r#"<{prefix}dataValidation type="custom" allowBlank="1" showErrorMessage="1" sqref="{area}"><{prefix}formula1>{}</{prefix}formula1></{prefix}dataValidation>"#,
        escape(condition)
    );
    if grow(xml, "dataValidations", &rule)?.is_none() {
        let list =
            format!(r#"<{prefix}dataValidations count="1">{rule}</{prefix}dataValidations>"#);
        xml.insert_str(after(&all, BEFORE_FORMATS)?, &list);
    }
    Ok(())
}

/// A list of the part and how many entries it holds.
fn counted<'a>(all: &'a [Element], name: &str) -> Option<(&'a Element, usize)> {
    let list = all
        .iter()
        .find(|one| one.local() == name && one.depth == 2)?;
    let inside = |one: &&Element| one.depth == 3 && list.whole.contains(&one.head.start);
    Some((list, all.iter().filter(inside).count()))
}

/// Adds one entry to a list that counts its entries.
fn grow(xml: &mut String, name: &str, entry: &str) -> Result<Option<usize>, ParseError> {
    let all = elements(xml)?;
    let Some((list, known)) = counted(&all, name) else {
        return Ok(None);
    };
    set_attribute(xml, list, "count", &(known + 1).to_string());
    let all = elements(xml)?;
    let (list, _) = counted(&all, name).ok_or(ParseError::Xml)?;
    append(xml, list, entry);
    Ok(Some(known))
}

/// Adds a background to the styles and gives its number.
fn put_style(xml: &mut String, colour: &str) -> Result<u32, ParseError> {
    let all = elements(xml)?;
    let prefix = all.first().map_or("", Element::prefix).to_owned();
    let style = format!(
        r#"<{prefix}dxf><{prefix}fill><{prefix}patternFill><{prefix}bgColor rgb="{colour}"/></{prefix}patternFill></{prefix}fill></{prefix}dxf>"#
    );
    let Some(known) = grow(xml, "dxfs", &style)? else {
        let before = [
            "numFmts",
            "fonts",
            "fills",
            "borders",
            "cellStyleXfs",
            "cellXfs",
            "cellStyles",
        ];
        let list = format!(r#"<{prefix}dxfs count="1">{style}</{prefix}dxfs>"#);
        xml.insert_str(after(&all, &before)?, &list);
        return Ok(0);
    };
    u32::try_from(known).map_err(|_| ParseError::Limit)
}

/// Asks the spreadsheet program to calculate everything when it opens the file.
fn calculate_on_load(xml: &mut String) -> Result<(), ParseError> {
    let all = elements(xml)?;
    let known = all
        .iter()
        .find(|one| one.local() == "calcPr" && one.depth == 2);
    if let Some(known) = known {
        set_attribute(xml, known, "fullCalcOnLoad", "1");
        return Ok(());
    }
    let before = [
        "fileVersion",
        "fileSharing",
        "workbookPr",
        "workbookProtection",
        "bookViews",
        "sheets",
        "functionGroups",
        "externalReferences",
        "definedNames",
    ];
    let prefix = all.first().map_or("", Element::prefix);
    let tag = format!(r#"<{prefix}calcPr fullCalcOnLoad="1"/>"#);
    xml.insert_str(after(&all, &before)?, &tag);
    Ok(())
}

/// The parts of a package that a change can touch.
struct Parts {
    book: String,
    sheet: String,
    styles: Option<String>,
}

fn parts(package: &mut Package<'_>) -> Edited<Parts> {
    let root = package.relationships("")?;
    let book = root
        .values()
        .find(|one| one.relation_type.ends_with("/officeDocument"))
        .ok_or(ParseError::Xml)?
        .path
        .clone();
    let links = package.relationships(&book)?;
    let xml = package.part(&book)?;
    let mut sheet = None;
    visit(&xml, "workbook", |event, depth| {
        let Xml::Start(tag) = event else {
            return Ok(());
        };
        if depth != 3 || tag.local_name().as_ref() != "sheet" || sheet.is_some() {
            return Ok(());
        }
        let hidden = attribute(tag, "state")?.is_some_and(|state| state != "visible");
        let id = relationship_id(tag)?;
        sheet = links
            .get(&id)
            .filter(|link| !hidden && link.relation_type.ends_with("/worksheet"))
            .map(|link| link.path.clone());
        Ok(())
    })?;
    let styles = links
        .values()
        .find(|one| one.relation_type.ends_with("/styles"))
        .map(|one| one.path.clone());
    Ok(Parts {
        book,
        sheet: sheet.ok_or(SheetEditError::NoSheet)?,
        styles,
    })
}

fn text_of(package: &mut Package<'_>, name: &str) -> Result<String, ParseError> {
    let text = String::from_utf8(package.part(name)?).map_err(|_| ParseError::Xml)?;
    Ok(text.trim_start_matches('\u{FEFF}').to_owned())
}

fn shown(cell: Option<&SheetCell>) -> Option<String> {
    let cell = cell?;
    if let Some(formula) = &cell.formula {
        return Some(format!("={}", formula.trim_start_matches('=')));
    }
    match &cell.value {
        CellValue::Empty => None,
        CellValue::Number(number) => Some(number.to_string()),
        CellValue::Text(text) | CellValue::Error(text) => Some(text.clone()),
        CellValue::Bool(value) => Some(value.to_string().to_uppercase()),
    }
}

/// Works on one sheet and keeps what a reviewer has to read.
struct Editor {
    sheet: Sheet,
    xml: String,
    styles: Option<String>,
    diff: Vec<String>,
    formulas: Vec<((u32, u32), String)>,
}

impl Editor {
    fn note(&mut self, place: &str, before: Option<String>, now: &str) {
        self.diff.push(format!("@@ {}!{place} @@", self.sheet.name));
        self.diff.extend(before.map(|text| format!("-{text}")));
        self.diff.push(format!("+{now}"));
    }

    fn change(&mut self, change: &SheetChange) -> Edited<()> {
        let area = place(&change.target)?;
        let written = area.written();
        match change.kind {
            SheetChangeKind::Column => self.column(change, area),
            SheetChangeKind::Formula => self.formula(change, area),
            SheetChangeKind::ConditionalFormat => {
                let (condition, fill) = match &change.condition {
                    Some(condition) => (formula(condition)?, colour(&change.value)?),
                    None => (formula(&change.value)?, HIGHLIGHT.to_owned()),
                };
                let styles = self.styles.as_mut().ok_or(ParseError::Xml)?;
                let style = put_style(styles, &fill)?;
                put_format(&mut self.xml, &written, &condition, style)?;
                self.note(&written, None, &format!("#{} ={condition}", &fill[2..]));
                Ok(())
            }
            SheetChangeKind::Validation => {
                let condition = formula(change.condition.as_ref().unwrap_or(&change.value))?;
                put_validation(&mut self.xml, &written, &condition)?;
                self.note(&written, None, &format!("✓ ={condition}"));
                Ok(())
            }
        }
    }

    fn column(&mut self, change: &SheetChange, area: Place) -> Edited<()> {
        let col = area.cols.0;
        if area.rows != (0, MAX_ROWS - 1) {
            return Err(SheetEditError::Target(change.target.clone()));
        }
        let used = |cell: &SheetCell| cell.formula.is_some() || cell.value != CellValue::Empty;
        let mut filled = self.sheet.cells.iter().filter(|(_, cell)| used(cell));
        if filled.clone().any(|((_, at), _)| *at == col) {
            return Err(SheetEditError::ColumnInUse(column_name(col)));
        }
        let row = filled.next().map_or(0, |((row, _), _)| *row);
        let name = change.value.trim();
        let prefix = self.prefix()?;
        let inside = format!(
            r#"<{prefix}is><{prefix}t xml:space="preserve">{}</{prefix}t></{prefix}is>"#,
            escape(name)
        );
        put_cell(&mut self.xml, (row, col), r#" t="inlineStr""#, &inside)?;
        let cell = SheetCell {
            value: CellValue::Text(name.to_owned()),
            ..SheetCell::default()
        };
        self.sheet.cells.insert((row, col), cell);
        self.note(&format!("{}{}", column_name(col), row + 1), None, name);
        Ok(())
    }

    fn formula(&mut self, change: &SheetChange, area: Place) -> Edited<()> {
        let at = (area.rows.0, area.cols.0);
        if at != (area.rows.1, area.cols.1) {
            return Err(SheetEditError::Target(change.target.clone()));
        }
        let known = self.sheet.cells.get(&at);
        if known.is_some_and(|cell| cell.in_array) {
            return Err(SheetEditError::Bound(area.written()));
        }
        let before = shown(known);
        let text = formula(&change.value)?;
        let prefix = self.prefix()?;
        let inside = format!("<{prefix}f>{}</{prefix}f>", escape(&text));
        put_cell(&mut self.xml, at, "", &inside)?;
        let cell = SheetCell {
            formula: Some(text.clone()),
            ..SheetCell::default()
        };
        self.sheet.cells.insert(at, cell);
        self.note(&area.written(), before, &format!("={text}"));
        self.formulas.retain(|(known, _)| *known != at);
        self.formulas.push((at, text));
        Ok(())
    }

    fn prefix(&self) -> Result<String, ParseError> {
        let all = elements(&self.xml)?;
        Ok(all.first().map_or("", Element::prefix).to_owned())
    }
}

/// Makes a changed copy of a workbook. Everything that no change names stays as it is stored.
pub fn change_workbook(
    filename: &str,
    bytes: &[u8],
    changes: &[SheetChange],
) -> Edited<ChangedWorkbook> {
    let lower = filename.to_ascii_lowercase();
    if ![".xlsx", ".xlsm"].iter().any(|end| lower.ends_with(end)) {
        return Err(SheetEditError::Format);
    }
    if changes.is_empty() || changes.len() > MAX_CHANGES {
        return Err(SheetEditError::Count);
    }
    let first_sheet = |bytes: &[u8]| -> Edited<Sheet> {
        read_workbook(filename, bytes)?
            .and_then(|book| book.sheets.into_iter().find(|sheet| !sheet.hidden))
            .ok_or(SheetEditError::NoSheet)
    };
    let sheet = first_sheet(bytes)?;
    let mut package = Package::open(bytes)?;
    let names = parts(&mut package)?;
    let styles = names.styles.as_ref();
    let mut editor = Editor {
        sheet,
        xml: text_of(&mut package, &names.sheet)?,
        styles: styles.map(|name| text_of(&mut package, name)).transpose()?,
        diff: Vec::new(),
        formulas: Vec::new(),
    };
    for change in changes {
        editor.change(change)?;
    }
    let mut book = text_of(&mut package, &names.book)?;
    calculate_on_load(&mut book)?;
    let mut contents = HashMap::from([
        (names.sheet.as_str(), editor.xml.as_bytes()),
        (names.book.as_str(), book.as_bytes()),
    ]);
    if let (Some(name), Some(xml)) = (&names.styles, &editor.styles) {
        contents.insert(name, xml.as_bytes());
    }
    let made = rewrite::package(bytes, &contents)?;
    let sheet = first_sheet(&made)?;
    for (at, text) in &editor.formulas {
        let kept = sheet.cells.get(at).and_then(|cell| cell.formula.as_deref());
        if kept.map(|kept| kept.trim_start_matches('=')) != Some(text) {
            let name = format!("{}{}", column_name(at.1), at.0 + 1);
            return Err(SheetEditError::Lost(name));
        }
    }
    Ok(ChangedWorkbook {
        bytes: made,
        diff: editor.diff,
    })
}

#[cfg(test)]
mod tests;
