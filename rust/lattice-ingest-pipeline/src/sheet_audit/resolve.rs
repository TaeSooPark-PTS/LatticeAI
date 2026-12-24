use std::collections::HashMap;

use super::formula::{parse, shifted, Corner, Expr, Op, Reference, MAX_COLS, MAX_ROWS};
use super::model::{Area, NamedTable, Workbook, WorkbookFormat};
use super::report::NoteKind;

const MAX_NAME_DEPTH: usize = 16;

/// What a formula reads.
#[derive(Debug, Default)]
pub struct Inputs {
    pub areas: Vec<Area>,
    pub broken: Vec<String>,
    pub notes: Vec<NoteKind>,
}

/// Turns references, names and table columns into areas of the workbook.
pub struct Resolver<'a> {
    workbook: &'a Workbook,
    sheets: HashMap<String, usize>,
    names: HashMap<(Option<usize>, String), Option<Expr>>,
    tables: HashMap<String, &'a NamedTable>,
}

#[derive(Clone, Copy)]
pub struct Place {
    pub sheet: usize,
    pub row: u32,
    pub col: u32,
}

fn bounds(first: Option<u32>, last: Option<u32>, limit: u32) -> (u32, u32) {
    match (first, last) {
        (Some(first), Some(last)) => (first.min(last), first.max(last)),
        _ => (0, limit - 1),
    }
}

fn area(sheet: usize, first: &Corner, last: &Corner) -> Area {
    let at = |axis: Option<super::formula::Axis>| axis.map(|axis| axis.at);
    let (first_row, last_row) = bounds(at(first.row), at(last.row), MAX_ROWS);
    let (first_col, last_col) = bounds(at(first.col), at(last.col), MAX_COLS);
    Area {
        sheet,
        first_col,
        last_col,
        first_row,
        last_row,
    }
}

fn intersection(left: &Area, right: &Area) -> Option<Area> {
    let area = Area {
        sheet: left.sheet,
        first_col: left.first_col.max(right.first_col),
        last_col: left.last_col.min(right.last_col),
        first_row: left.first_row.max(right.first_row),
        last_row: left.last_row.min(right.last_row),
    };
    (left.sheet == right.sheet
        && area.first_col <= area.last_col
        && area.first_row <= area.last_row)
        .then_some(area)
}

fn hull(left: &Area, right: &Area) -> Option<Area> {
    (left.sheet == right.sheet).then(|| Area {
        sheet: left.sheet,
        first_col: left.first_col.min(right.first_col),
        last_col: left.last_col.max(right.last_col),
        first_row: left.first_row.min(right.first_row),
        last_row: left.last_row.max(right.last_row),
    })
}

/// Functions that look at where a reference points and not at what it holds.
fn ignores_values(name: &str) -> bool {
    matches!(
        name,
        "ROW"
            | "ROWS"
            | "COLUMN"
            | "COLUMNS"
            | "AREAS"
            | "SHEET"
            | "SHEETS"
            | "ISREF"
            | "ISFORMULA"
            | "FORMULATEXT"
            | "FORMULA"
    )
}

/// The rows and columns that a structured reference selects.
struct Selector {
    this_row: bool,
    items: Vec<String>,
    columns: Vec<String>,
}

fn selector(text: &str) -> Selector {
    let text = text.trim();
    let (this_row, text) = match text.strip_prefix('@') {
        Some(rest) => (true, rest.trim()),
        None => (false, text),
    };
    let mut parts = Vec::new();
    if text.starts_with('[') {
        let mut current = None::<String>;
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            match (ch, current.as_mut()) {
                ('\'', Some(part)) => part.extend(chars.next()),
                ('[', None) => current = Some(String::new()),
                (']', Some(_)) => parts.extend(current.take()),
                (_, Some(part)) => part.push(ch),
                (_, None) => {}
            }
        }
    } else if !text.is_empty() {
        let mut part = String::new();
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            if ch == '\'' {
                part.extend(chars.next());
            } else {
                part.push(ch);
            }
        }
        parts.push(part);
    }
    let (items, columns): (Vec<_>, Vec<_>) =
        parts.into_iter().partition(|part| part.starts_with('#'));
    Selector {
        this_row: this_row
            || items
                .iter()
                .any(|item| item.eq_ignore_ascii_case("#this row")),
        items,
        columns,
    }
}

fn table_area(table: &NamedTable, text: &str, row: u32) -> Option<Area> {
    let selector = selector(text);
    let column = |name: &String| {
        let at = table
            .columns
            .iter()
            .position(|column| column.to_lowercase() == name.trim().to_lowercase())?;
        table.area.first_col.checked_add(u32::try_from(at).ok()?)
    };
    let mut area = table.area;
    if let (Some(first), Some(last)) = (selector.columns.first(), selector.columns.last()) {
        let (first, last) = (column(first)?, column(last)?);
        area.first_col = first.min(last);
        area.last_col = first.max(last);
    }
    let data = (
        table.area.first_row.saturating_add(table.header_rows),
        table.area.last_row.saturating_sub(table.totals_rows),
    );
    let has = |name: &str| {
        selector
            .items
            .iter()
            .any(|item| item.eq_ignore_ascii_case(name))
    };
    if selector.this_row {
        (area.first_row, area.last_row) = (row, row);
    } else if !has("#all") {
        let (header, totals) = (has("#headers"), has("#totals"));
        let body = has("#data") || !(header || totals);
        area.first_row = match (header, body) {
            (true, _) => table.area.first_row,
            (false, true) => data.0,
            (false, false) => data.1.saturating_add(1),
        };
        area.last_row = match (totals, body) {
            (true, _) => table.area.last_row,
            (false, true) => data.1,
            (false, false) => data.0.saturating_sub(1),
        };
    }
    (area.first_row <= area.last_row).then_some(area)
}

impl<'a> Resolver<'a> {
    pub fn new(workbook: &'a Workbook) -> Self {
        let dialect = workbook.format.dialect();
        Self {
            sheets: workbook
                .sheets
                .iter()
                .enumerate()
                .map(|(index, sheet)| (sheet.name.to_lowercase(), index))
                .collect(),
            names: workbook
                .names
                .iter()
                .map(|name| {
                    let key = (name.sheet, name.name.to_lowercase());
                    (key, parse(&name.formula, dialect).ok())
                })
                .collect(),
            tables: workbook
                .tables
                .iter()
                .map(|table| (table.name.to_lowercase(), table))
                .collect(),
            workbook,
        }
    }

    pub fn inputs(&self, expr: &Expr, place: Place) -> Inputs {
        let mut inputs = Inputs::default();
        let mut has_locals = false;
        expr.walk(&mut |part| {
            has_locals |=
                matches!(part, Expr::Call { name, .. } if name == "LET" || name == "LAMBDA");
            true
        });
        self.collect(expr, place, 0, &mut inputs);
        if has_locals {
            inputs
                .notes
                .retain(|note| !matches!(note, NoteKind::UndefinedName { .. }));
        }
        inputs
    }

    /// The areas an argument names directly, or `None` if it is anything but a plain reference.
    pub fn direct(&self, expr: &Expr, place: Place) -> Option<Vec<Area>> {
        match expr {
            Expr::Reference(reference) => self.areas(reference, place, &mut Inputs::default()),
            Expr::Name { .. } | Expr::Table { .. } => {
                let mut inputs = Inputs::default();
                self.collect(expr, place, 0, &mut inputs);
                (inputs.broken.is_empty() && inputs.notes.is_empty()).then_some(inputs.areas)
            }
            _ => None,
        }
    }

    fn sheet(&self, name: &str) -> Option<usize> {
        self.sheets.get(&name.to_lowercase()).copied()
    }

    fn areas(&self, reference: &Reference, place: Place, inputs: &mut Inputs) -> Option<Vec<Area>> {
        if let Some(book) = &reference.book {
            inputs
                .notes
                .push(NoteKind::ExternalReference { book: book.clone() });
            return None;
        }
        let mut find = |name: &String| {
            let found = self.sheet(name);
            if found.is_none() {
                inputs.broken.push(name.clone());
            }
            found
        };
        let first = match &reference.sheet {
            Some(name) => find(name)?,
            None => place.sheet,
        };
        let last = match &reference.last_sheet {
            Some(name) => find(name)?,
            None => first,
        };
        let sheets = first.min(last)..=first.max(last);
        Some(
            sheets
                .map(|sheet| area(sheet, &reference.first, &reference.last))
                .collect(),
        )
    }

    fn collect(&self, expr: &Expr, place: Place, depth: usize, inputs: &mut Inputs) {
        match expr {
            Expr::Reference(reference) => {
                if let Some(areas) = self.areas(reference, place, inputs) {
                    inputs.areas.extend(areas);
                }
            }
            Expr::Error(name) if name == "#REF!" => inputs.broken.push(name.clone()),
            Expr::Name {
                book: Some(book), ..
            } => inputs
                .notes
                .push(NoteKind::ExternalReference { book: book.clone() }),
            Expr::Name { sheet, name, .. } => {
                self.collect_name(sheet.as_deref(), name, place, depth, inputs);
            }
            Expr::Table { table, selector } => {
                let found = if table.is_empty() {
                    self.workbook
                        .tables
                        .iter()
                        .find(|table| table.area.contains(place.sheet, place.row, place.col))
                } else {
                    self.tables.get(&table.to_lowercase()).copied()
                };
                match found.and_then(|table| table_area(table, selector, place.row)) {
                    Some(area) => inputs.areas.push(area),
                    None => inputs.broken.push(format!("{table}[{selector}]")),
                }
            }
            Expr::Chain { first, rest }
                if rest
                    .iter()
                    .all(|(op, _)| matches!(op, Op::Range | Op::Intersect)) =>
            {
                self.collect_range(first, rest, place, depth, inputs);
            }
            Expr::Negate(inner) | Expr::Percent(inner) => {
                self.collect(inner, place, depth, inputs);
            }
            Expr::Chain { first, rest } => {
                self.collect(first, place, depth, inputs);
                for (_, part) in rest {
                    self.collect(part, place, depth, inputs);
                }
            }
            Expr::Call { name, .. } if ignores_values(name) => {}
            Expr::Call { name, args } => {
                if matches!(name.as_str(), "INDIRECT" | "OFFSET") {
                    inputs.notes.push(NoteKind::DynamicReference {
                        function: name.clone(),
                    });
                }
                for part in args {
                    self.collect(part, place, depth, inputs);
                }
            }
            Expr::Union(parts) => {
                for part in parts {
                    self.collect(part, place, depth, inputs);
                }
            }
            _ => {}
        }
    }

    fn collect_name(
        &self,
        sheet: Option<&str>,
        name: &str,
        place: Place,
        depth: usize,
        inputs: &mut Inputs,
    ) {
        let key = name.to_lowercase();
        let local = match sheet {
            Some(sheet) => self.sheet(sheet),
            None => Some(place.sheet),
        };
        let found = self
            .names
            .get(&(local, key.clone()))
            .or_else(|| self.names.get(&(None, key.clone())));
        match found {
            Some(Some(expr)) if depth < MAX_NAME_DEPTH => {
                if self.workbook.format == WorkbookFormat::Xlsx {
                    let expr = shifted(expr, i64::from(place.row), i64::from(place.col));
                    self.collect(&expr, place, depth + 1, inputs);
                } else {
                    self.collect(expr, place, depth + 1, inputs);
                }
            }
            Some(_) => inputs.notes.push(NoteKind::UnreadFormula {
                formula: name.to_string(),
            }),
            None => match self.tables.get(&key) {
                Some(table) => inputs.areas.extend(table_area(table, "", place.row)),
                None => inputs.notes.push(NoteKind::UndefinedName {
                    name: name.to_string(),
                }),
            },
        }
    }

    fn collect_range(
        &self,
        first: &Expr,
        rest: &[(Op, Expr)],
        place: Place,
        depth: usize,
        inputs: &mut Inputs,
    ) {
        let single = |expr: &Expr| match self.direct(expr, place).as_deref() {
            Some([area]) => Some(*area),
            _ => None,
        };
        let known = single(first).and_then(|start| {
            rest.iter().try_fold(start, |area, (op, part)| {
                let part = single(part)?;
                match op {
                    Op::Range => hull(&area, &part),
                    _ => intersection(&area, &part),
                }
            })
        });
        if let Some(area) = known {
            inputs.areas.push(area);
            return;
        }
        if rest.iter().any(|(op, _)| *op == Op::Range) {
            inputs.notes.push(NoteKind::DynamicReference {
                function: ":".into(),
            });
        }
        self.collect(first, place, depth, inputs);
        for (_, part) in rest {
            self.collect(part, place, depth, inputs);
        }
    }
}
