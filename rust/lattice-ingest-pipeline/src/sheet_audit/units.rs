use std::collections::BTreeMap;

use serde::Serialize;

use super::formula::{Expr, Op};
use super::model::{Area, CellValue, Workbook};
use super::resolve::{Place, Resolver};

/// What a stored number counts.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Unit {
    /// What is measured, such as `KRW` or `mass`.
    pub dimension: String,
    /// The unit in one fixed spelling, such as `천원` or `kg`.
    pub symbol: String,
}

/// Recognises a unit written in a label. Implement it to use another unit catalogue.
pub trait UnitReader {
    /// `label` is the bare unit text, such as `kg` or `백만 원`. Unknown text must give `None`.
    fn read(&self, label: &str) -> Option<Unit>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitBasis {
    /// The number format of the cell shows the unit.
    Format,
    /// The label above or beside the cell names it.
    Label,
    /// The sheet names it once for all numbers, as in `(단위: 천원)`.
    SheetCaption,
    /// It follows from the cells that the formula reads.
    Computed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitUse {
    pub unit: Unit,
    pub basis: UnitBasis,
}

/// Common currencies, Korean money scales and physical units.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuiltinUnits;

const UNITS: &[(&str, &[&[&str]])] = &[
    (
        "KRW",
        &[
            &["원", "₩", "KRW", "won"],
            &["천원"],
            &["만원"],
            &["십만원"],
            &["백만원"],
            &["천만원"],
            &["억원"],
            &["십억원"],
            &["조원"],
        ],
    ),
    (
        "USD",
        &[
            &["USD", "US$", "$", "달러", "불"],
            &["천달러", "천불", "kUSD"],
            &["만달러", "만불"],
            &["백만달러", "백만불", "MUSD"],
            &["억달러", "억불"],
        ],
    ),
    ("EUR", &[&["EUR", "€", "유로"], &["천유로"], &["백만유로"]]),
    ("JPY", &[&["JPY", "엔"], &["천엔"], &["백만엔"], &["억엔"]]),
    ("GBP", &[&["GBP", "£"]]),
    ("CNY", &[&["CNY", "RMB", "위안"], &["만위안"]]),
    (
        "ratio",
        &[&["%", "퍼센트", "percent"], &["%p", "%P"], &["‰"]],
    ),
    ("people", &[&["명", "인"], &["천명"], &["만명"]]),
    (
        "count",
        &[&["개", "EA", "pcs"], &["건"], &["대"], &["회"], &["천개"]],
    ),
    (
        "mass",
        &[
            &["kg", "킬로그램"],
            &["g", "그램"],
            &["mg"],
            &["t", "톤", "ton"],
            &["lb"],
        ],
    ),
    (
        "length",
        &[
            &["m", "미터"],
            &["km"],
            &["cm"],
            &["mm"],
            &["in", "inch"],
            &["ft"],
        ],
    ),
    (
        "area",
        &[
            &["m²", "㎡", "m2", "제곱미터"],
            &["km²", "㎢"],
            &["평"],
            &["ha"],
        ],
    ),
    (
        "volume",
        &[&["L", "ℓ", "리터"], &["mL", "㎖"], &["m³", "㎥", "m3"]],
    ),
    (
        "time",
        &[
            &["s", "초", "sec"],
            &["분", "min"],
            &["시간", "h", "hr", "hours"],
            &["일", "days"],
            &["개월", "months"],
            &["년", "years"],
        ],
    ),
    ("energy", &[&["kWh"], &["MWh"], &["Wh"], &["J"], &["kJ"]]),
    ("power", &[&["kW"], &["MW"], &["W"]]),
    ("temperature", &[&["℃", "°C"], &["℉", "°F"], &["K"]]),
];

impl UnitReader for BuiltinUnits {
    fn read(&self, label: &str) -> Option<Unit> {
        let label: String = label.chars().filter(|ch| !ch.is_whitespace()).collect();
        let find = |same: &dyn Fn(&str) -> bool| {
            UNITS.iter().find_map(|(dimension, units)| {
                units
                    .iter()
                    .find(|names| names.iter().any(|name| same(name)))
                    .map(|names| Unit {
                        dimension: (*dimension).to_string(),
                        symbol: names[0].to_string(),
                    })
            })
        };
        find(&|name| name == label).or_else(|| {
            let safe = label.is_ascii() && label.len() >= 3;
            find(&|name| safe && name.eq_ignore_ascii_case(&label))
        })
    }
}

/// Reads the unit out of a heading such as `금액 (천원)`, `Weight [kg]` or `단위: 원`.
fn from_label(text: &str, reader: &dyn UnitReader) -> Option<Unit> {
    let text = text.trim();
    if text.chars().count() > 80 {
        return None;
    }
    // WHY: a heading of one Latin letter is more often a variable or an initial than a unit.
    if text.len() > 1 {
        if let Some(unit) = reader.read(text) {
            return Some(unit);
        }
    }
    let mut unit = None;
    let mut rest = text;
    while let Some(open) = rest.find(['(', '[', '（']) {
        let inside = rest[open..]
            .chars()
            .next()
            .map_or("", |ch| &rest[open + ch.len_utf8()..]);
        let Some(close) = inside.find([')', ']', '）']) else {
            break;
        };
        unit = caption(&inside[..close], reader)
            .or_else(|| reader.read(&inside[..close]))
            .or(unit);
        rest = &inside[close..];
    }
    unit.or_else(|| caption(text, reader))
}

/// Reads `단위: 천원` or `Unit: kg`.
fn caption(text: &str, reader: &dyn UnitReader) -> Option<Unit> {
    let text = text.trim().trim_matches(['(', ')', '[', ']', '（', '）']);
    let (name, unit) = text.split_once([':', '：'])?;
    let name: String = name.chars().filter(|ch| !ch.is_whitespace()).collect();
    matches!(name.to_lowercase().as_str(), "단위" | "unit" | "units")
        .then(|| reader.read(unit))
        .flatten()
}

/// Neighbouring numbers of one column that share a unit: first row, last row, unit.
type Run = (u32, u32, UnitUse);

/// Units that the workbook states, before any formula is followed.
pub struct Declared {
    cells: BTreeMap<(usize, u32, u32), UnitUse>,
    runs: BTreeMap<(usize, u32), Vec<Run>>,
}

const CAPTION_ROWS: u32 = 12;

impl Declared {
    pub fn read(workbook: &Workbook, reader: &dyn UnitReader) -> Self {
        let mut cells = BTreeMap::new();
        for (sheet, content) in workbook.sheets.iter().enumerate() {
            let captions: Vec<Unit> = content
                .cells
                .range(..(CAPTION_ROWS, 0))
                .filter_map(|(_, cell)| match &cell.value {
                    CellValue::Text(text) => caption(text, reader),
                    _ => None,
                })
                .collect();
            let sheet_unit = match captions.as_slice() {
                [only] => Some(only),
                _ => None,
            };
            let mut above: BTreeMap<u32, (u32, Option<Unit>)> = BTreeMap::new();
            let mut beside: Option<(u32, Unit)> = None;
            for ((row, col), cell) in &content.cells {
                if let (CellValue::Text(text), None) = (&cell.value, &cell.formula) {
                    let unit = from_label(text, reader);
                    if caption(text, reader).is_none() {
                        if let Some(unit) = &unit {
                            beside = Some((*row, unit.clone()));
                        }
                    }
                    let continued = above
                        .get(col)
                        .filter(|(last, _)| *last + 1 == *row)
                        .and_then(|(_, unit)| unit.clone());
                    above.insert(*col, (*row, unit.or(continued)));
                    continue;
                }
                let is_number = matches!(cell.value, CellValue::Number(_));
                if !is_number && cell.formula.is_none() {
                    continue;
                }
                let format = cell
                    .format_unit
                    .as_deref()
                    .and_then(|text| reader.read(text))
                    .map(|unit| (unit, UnitBasis::Format));
                let column = above.get(col).and_then(|(_, unit)| unit.clone());
                let label = column
                    .or_else(|| {
                        beside
                            .as_ref()
                            .filter(|(at, _)| at == row)
                            .map(|(_, unit)| unit.clone())
                    })
                    .map(|unit| (unit, UnitBasis::Label));
                let shared = sheet_unit.map(|unit| (unit.clone(), UnitBasis::SheetCaption));
                if let Some((unit, basis)) = format.or(label).or(shared) {
                    cells.insert((sheet, *col, *row), UnitUse { unit, basis });
                }
            }
        }
        let mut runs: BTreeMap<(usize, u32), Vec<Run>> = BTreeMap::new();
        for ((sheet, col, row), used) in &cells {
            let column = runs.entry((*sheet, *col)).or_default();
            match column.last_mut() {
                Some((_, last, unit)) if unit == used => *last = *row,
                _ => column.push((*row, *row, used.clone())),
            }
        }
        Self { cells, runs }
    }

    pub fn at(&self, place: Place) -> Option<&UnitUse> {
        self.cells.get(&(place.sheet, place.col, place.row))
    }

    fn within(&self, area: &Area) -> Vec<&UnitUse> {
        let mut output: Vec<&UnitUse> = Vec::new();
        let first = (area.sheet, area.first_col);
        let last = (area.sheet, area.last_col);
        for (_, column) in self.runs.range(first..=last) {
            let start = column.partition_point(|(_, end, _)| *end < area.first_row);
            for (from, _, used) in &column[start..] {
                if *from > area.last_row {
                    break;
                }
                if output.iter().all(|seen| seen.unit != used.unit) {
                    output.push(used);
                }
            }
        }
        output
    }
}

/// The unit of an expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Measure {
    Unknown,
    /// A plain number, such as a literal or a ratio of two equal units.
    Plain,
    /// A number that converts between units when multiplied.
    Factor,
    Known(UnitUse),
}

pub struct UnitCheck<'a> {
    pub resolver: &'a Resolver<'a>,
    pub declared: &'a Declared,
    /// Units worked out for formulas that were already followed.
    pub computed: &'a BTreeMap<(usize, u32, u32), UnitUse>,
    pub mismatches: Vec<(UnitUse, UnitUse)>,
}

fn is_factor(value: f64) -> bool {
    let value = value.abs();
    let power = value.log10();
    (value > 0.0 && power.abs() >= 1.0 && power.fract() == 0.0)
        || [
            7.0, 12.0, 24.0, 30.0, 52.0, 60.0, 365.0, 1024.0, 3600.0, 86_400.0,
        ]
        .contains(&value)
        || (value > 0.0 && value < 0.01)
}

impl UnitCheck<'_> {
    fn same(&mut self, parts: Vec<Measure>) -> Measure {
        let mut first: Option<UnitUse> = None;
        let (mut unknown, mut plain) = (false, false);
        for part in parts {
            match part {
                Measure::Unknown => unknown = true,
                Measure::Plain | Measure::Factor => plain = true,
                Measure::Known(used) => match &first {
                    Some(kept) if kept.unit != used.unit => {
                        self.mismatches.push((kept.clone(), used));
                        return Measure::Unknown;
                    }
                    Some(_) => {}
                    None => first = Some(used),
                },
            }
        }
        match first {
            Some(used) if !unknown => Measure::Known(used),
            None if plain && !unknown => Measure::Plain,
            _ => Measure::Unknown,
        }
    }

    fn cell(&self, place: Place) -> Measure {
        let used = self
            .declared
            .at(place)
            .or_else(|| self.computed.get(&(place.sheet, place.col, place.row)));
        used.map_or(Measure::Unknown, |used| Measure::Known(used.clone()))
    }

    fn values(&self, expr: &Expr, place: Place) -> Vec<Measure> {
        let areas = self.resolver.direct(expr, place).unwrap_or_default();
        let mut output = Vec::new();
        for area in areas {
            if area.first_row == area.last_row && area.first_col == area.last_col {
                output.push(self.cell(Place {
                    sheet: area.sheet,
                    row: area.first_row,
                    col: area.first_col,
                }));
            } else {
                let used = self.declared.within(&area);
                if used.is_empty() {
                    output.push(Measure::Unknown);
                }
                output.extend(used.into_iter().cloned().map(Measure::Known));
            }
        }
        output
    }

    fn arguments(&mut self, args: &[Expr], place: Place) -> Measure {
        let mut parts = Vec::new();
        for arg in args {
            match arg {
                Expr::Reference(_) | Expr::Name { .. } | Expr::Table { .. } => {
                    parts.extend(self.values(arg, place));
                }
                _ => parts.push(self.measure(arg, place)),
            }
        }
        self.same(parts)
    }

    fn multiply(left: Measure, op: Op, right: Measure) -> Measure {
        let is_ratio = |used: &UnitUse| used.unit.dimension == "ratio";
        match (left, op, right) {
            (Measure::Plain, _, Measure::Plain) => Measure::Plain,
            (Measure::Known(used), _, Measure::Plain) => Measure::Known(used),
            (Measure::Plain, Op::Multiply, Measure::Known(used)) => Measure::Known(used),
            (Measure::Known(left), Op::Divide, Measure::Known(right))
                if left.unit == right.unit =>
            {
                Measure::Plain
            }
            (Measure::Known(left), _, Measure::Known(right)) if is_ratio(&right) => {
                Measure::Known(left)
            }
            (Measure::Known(left), Op::Multiply, Measure::Known(right)) if is_ratio(&left) => {
                Measure::Known(right)
            }
            _ => Measure::Unknown,
        }
    }

    pub fn measure(&mut self, expr: &Expr, place: Place) -> Measure {
        match expr {
            Expr::Number { value, .. } if is_factor(*value) => Measure::Factor,
            Expr::Number { .. } | Expr::Percent(_) => Measure::Plain,
            Expr::Negate(inner) => self.measure(inner, place),
            Expr::Reference(_) | Expr::Name { .. } | Expr::Table { .. } => {
                match self.values(expr, place).as_slice() {
                    [only] => only.clone(),
                    _ => Measure::Unknown,
                }
            }
            Expr::Chain { first, rest } => {
                let mut parts = vec![self.measure(first, place)];
                for (_, part) in rest {
                    parts.push(self.measure(part, place));
                }
                match rest[0].0 {
                    Op::Add | Op::Subtract => self.same(parts),
                    op if op.is_comparison() => {
                        self.same(parts);
                        Measure::Unknown
                    }
                    Op::Multiply | Op::Divide => {
                        let mut parts = parts.into_iter();
                        let start = parts.next().unwrap_or(Measure::Unknown);
                        rest.iter()
                            .zip(parts)
                            .fold(start, |left, ((op, _), right)| {
                                Self::multiply(left, *op, right)
                            })
                    }
                    _ => Measure::Unknown,
                }
            }
            Expr::Call { name, args } => self.call(name, args, place),
            _ => Measure::Unknown,
        }
    }

    fn call(&mut self, name: &str, args: &[Expr], place: Place) -> Measure {
        match name {
            "SUM" | "MIN" | "MAX" | "AVERAGE" | "MEDIAN" => self.arguments(args, place),
            "SUBTOTAL" => self.arguments(args.get(1..).unwrap_or_default(), place),
            "AGGREGATE" => self.arguments(args.get(2..).unwrap_or_default(), place),
            "SUMIF" | "AVERAGEIF" => {
                let summed = args.get(2).or_else(|| args.first());
                self.arguments(summed.map_or(&[], std::slice::from_ref), place)
            }
            "SUMIFS" | "AVERAGEIFS" => self.arguments(args.get(..1).unwrap_or_default(), place),
            "ABS" | "ROUND" | "ROUNDUP" | "ROUNDDOWN" | "INT" | "TRUNC" | "N" => {
                for arg in args.iter().skip(1) {
                    self.measure(arg, place);
                }
                args.first()
                    .map_or(Measure::Unknown, |arg| self.measure(arg, place))
            }
            "IF" | "IFERROR" | "IFNA" => {
                let skipped = usize::from(name == "IF");
                let parts: Vec<Measure> = args.iter().map(|arg| self.measure(arg, place)).collect();
                let mut known = parts
                    .into_iter()
                    .skip(skipped)
                    .filter(|part| !matches!(part, Measure::Plain | Measure::Factor));
                let first = known.next().unwrap_or(Measure::Unknown);
                if known.all(|part| part == first) {
                    first
                } else {
                    Measure::Unknown
                }
            }
            _ => {
                for arg in args {
                    self.measure(arg, place);
                }
                Measure::Unknown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_give_units_only_where_they_name_one() {
        let symbol = |text| from_label(text, &BuiltinUnits).map(|unit| unit.symbol);
        assert_eq!(symbol("금액 (만 원)").as_deref(), Some("만원"));
        assert_eq!(symbol("(단위 : 천원)").as_deref(), Some("천원"));
        assert_eq!(symbol("Weight [kg]").as_deref(), Some("kg"));
        assert_eq!(symbol("매출(전년) (억원)").as_deref(), Some("억원"));
        assert_eq!(symbol("Price (usd)").as_deref(), Some("USD"));
        assert_eq!(symbol("서울(본사)"), None);
        assert_eq!(symbol("비고: 원"), None);
    }
}
