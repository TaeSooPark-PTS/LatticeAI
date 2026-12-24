use std::collections::{BTreeMap, BTreeSet};

use super::formula::{parse, relative_form, render, shifted, Expr, Op};
use super::graph::Graph;
use super::model::{Area, CellValue, Workbook};
use super::report::{
    address, area_address, AuditNote, AuditReport, CellAddress, Finding, Issue, NoteKind,
};
use super::resolve::{Inputs, Place, Resolver};
use super::units::{Declared, Measure, UnitBasis, UnitCheck, UnitReader, UnitUse};

const MAX_LISTED_INPUTS: usize = 20;
/// Longest run of deviating cells between two copies of one formula.
const MAX_PATTERN_GAP: u32 = 3;

struct Node<'a> {
    place: Place,
    text: &'a str,
    expr: Option<Expr>,
    /// Equal for formulas that are copies of each other. Empty for unread and array formulas.
    form: String,
    inputs: Inputs,
}

type Cells<T> = BTreeMap<(usize, u32), Vec<(u32, T)>>;

fn within<'a, T>(cells: &'a Cells<T>, area: &Area) -> impl Iterator<Item = (usize, u32, u32)> + 'a {
    let area = *area;
    cells
        .range((area.sheet, area.first_col)..=(area.sheet, area.last_col))
        .flat_map(move |((sheet, col), rows)| {
            let start = rows.partition_point(|(row, _)| *row < area.first_row);
            rows[start..]
                .iter()
                .take_while(move |(row, _)| *row <= area.last_row)
                .map(move |(row, _)| (*sheet, *row, *col))
        })
}

struct Audit<'a> {
    workbook: &'a Workbook,
    nodes: Vec<Node<'a>>,
    graph: Graph,
    findings: Vec<(usize, u32, u32, Finding)>,
    notes: Vec<AuditNote>,
}

pub fn audit(workbook: &Workbook, reader: &dyn UnitReader) -> AuditReport {
    let resolver = Resolver::new(workbook);
    let dialect = workbook.format.dialect();
    let mut nodes = Vec::new();
    for (sheet, content) in workbook.sheets.iter().enumerate() {
        for ((row, col), cell) in &content.cells {
            let Some(text) = cell.formula.as_deref() else {
                continue;
            };
            let place = Place {
                sheet,
                row: *row,
                col: *col,
            };
            let expr = parse(text, dialect).ok();
            nodes.push(Node {
                place,
                text,
                form: expr
                    .as_ref()
                    .filter(|_| !cell.in_array)
                    .map_or_else(String::new, |expr| relative_form(expr, *row, *col)),
                inputs: expr
                    .as_ref()
                    .map_or_else(Inputs::default, |expr| resolver.inputs(expr, place)),
                expr,
            });
        }
    }
    nodes.sort_by_key(|node| (node.place.sheet, node.place.col, node.place.row));
    let places = nodes
        .iter()
        .map(|node| (node.place.sheet, node.place.col, node.place.row))
        .collect();
    let mut graph = Graph::new(places);
    for (index, node) in nodes.iter().enumerate() {
        graph.connect(index, &node.inputs.areas);
    }
    let mut audit = Audit {
        workbook,
        nodes,
        graph,
        findings: Vec::new(),
        notes: Vec::new(),
    };
    audit.references();
    let order = audit.graph.order();
    if !order.complete {
        audit.notes.push(AuditNote {
            at: None,
            kind: NoteKind::GraphLimit,
        });
    }
    audit.circles(&order.groups);
    audit.errors(&order.groups);
    audit.constants();
    audit.patterns();
    audit.hidden_inputs();
    let declared = Declared::read(workbook, reader);
    audit.omissions(&resolver, &declared);
    audit.units(&order.groups, &resolver, &declared);
    audit
        .findings
        .sort_by_key(|(sheet, row, col, _)| (*sheet, *row, *col));
    AuditReport {
        format: workbook.format,
        sheets: workbook.sheets.len(),
        cells: workbook.sheets.iter().map(|sheet| sheet.cells.len()).sum(),
        formulas: audit.nodes.len(),
        macro_parts: workbook.macro_parts.clone(),
        findings: audit.findings.into_iter().map(|entry| entry.3).collect(),
        notes: audit.notes,
    }
}

fn shown(node: &Node<'_>) -> String {
    node.expr
        .as_ref()
        .map_or_else(|| node.text.to_string(), render)
}

impl Audit<'_> {
    fn address(&self, place: Place) -> CellAddress {
        address(self.workbook, place.sheet, place.row, place.col)
    }

    fn report(&mut self, place: Place, issue: Issue) {
        let formula = self
            .graph
            .find(place.sheet, place.row, place.col)
            .map(|index| shown(&self.nodes[index]));
        let finding = Finding {
            at: self.address(place),
            severity: issue.severity(),
            formula,
            issue,
        };
        self.findings
            .push((place.sheet, place.row, place.col, finding));
    }

    fn references(&mut self) {
        let mut found = Vec::new();
        for node in &self.nodes {
            if node.expr.is_none() {
                self.notes.push(AuditNote {
                    at: Some(self.address(node.place)),
                    kind: NoteKind::UnreadFormula {
                        formula: node.text.to_string(),
                    },
                });
            }
            for (index, kind) in node.inputs.notes.iter().enumerate() {
                if !node.inputs.notes[..index].contains(kind) {
                    self.notes.push(AuditNote {
                        at: Some(self.address(node.place)),
                        kind: kind.clone(),
                    });
                }
            }
            for target in node.inputs.broken.iter().collect::<BTreeSet<_>>() {
                found.push((node.place, target.clone()));
            }
        }
        for (place, target) in found {
            self.report(place, Issue::BrokenReference { target });
        }
    }

    fn circles(&mut self, groups: &[Vec<usize>]) {
        for group in groups {
            let circular =
                group.len() > 1 || group.iter().any(|node| self.graph.reads_itself(*node));
            if !circular {
                continue;
            }
            let path = self.graph.cycle(group);
            let Some(first) = path.first() else {
                continue;
            };
            let issue = Issue::CircularReference {
                path: path
                    .iter()
                    .map(|node| self.address(self.nodes[*node].place))
                    .collect(),
                members: group.len(),
                iterative: self.workbook.iterative,
            };
            self.report(self.nodes[*first].place, issue);
        }
    }

    fn value(&self, place: Place) -> Option<&CellValue> {
        self.workbook.sheets[place.sheet]
            .cells
            .get(&(place.row, place.col))
            .map(|cell| &cell.value)
    }

    fn collect_cells<T>(
        &self,
        select: impl Fn(Place, &super::model::SheetCell) -> Option<T>,
    ) -> Cells<T> {
        let mut output: Cells<T> = BTreeMap::new();
        for (sheet, content) in self.workbook.sheets.iter().enumerate() {
            for ((row, col), cell) in &content.cells {
                let place = Place {
                    sheet,
                    row: *row,
                    col: *col,
                };
                if let Some(value) = select(place, cell) {
                    output.entry((sheet, *col)).or_default().push((*row, value));
                }
            }
        }
        output
    }

    /// Reports every saved error, and for one that was passed on the cell where it began.
    fn errors(&mut self, groups: &[Vec<usize>]) {
        let errors =
            self.collect_cells(|_, cell| matches!(cell.value, CellValue::Error(_)).then_some(()));
        let mut found = Vec::new();
        let mut origins: BTreeMap<(usize, u32, u32), Place> = BTreeMap::new();
        for index in groups.iter().flatten() {
            let node = &self.nodes[*index];
            let place = node.place;
            let Some(CellValue::Error(error)) = self.value(place) else {
                continue;
            };
            let source = node
                .inputs
                .areas
                .iter()
                .filter_map(|area| {
                    within(&errors, area).find(|at| *at != (place.sheet, place.row, place.col))
                })
                .min();
            let origin = source.map(|(sheet, row, col)| {
                let direct = Place { sheet, row, col };
                origins.get(&(sheet, row, col)).copied().unwrap_or(direct)
            });
            if let Some(origin) = origin {
                origins.insert((place.sheet, place.row, place.col), origin);
            }
            found.push((
                place,
                Issue::ErrorValue {
                    error: error.clone(),
                    source: origin.map(|origin| self.address(origin)),
                },
            ));
        }
        for ((sheet, col), rows) in &errors {
            for (row, ()) in rows {
                let place = Place {
                    sheet: *sheet,
                    row: *row,
                    col: *col,
                };
                if self.graph.find(*sheet, *row, *col).is_none() {
                    if let Some(CellValue::Error(error)) = self.value(place) {
                        let error = error.clone();
                        found.push((
                            place,
                            Issue::ErrorValue {
                                error,
                                source: None,
                            },
                        ));
                    }
                }
            }
        }
        for (place, issue) in found {
            self.report(place, issue);
        }
    }

    fn constants(&mut self) {
        let mut found = Vec::new();
        for node in &self.nodes {
            let mut constants = Vec::new();
            if let Some(expr) = &node.expr {
                literals(expr, Context::Term, &mut constants);
            }
            if !constants.is_empty() {
                found.push((node.place, constants));
            }
        }
        for (place, constants) in found {
            self.report(place, Issue::HardcodedConstant { constants });
        }
    }

    /// Looks for cells that break a run of copied formulas, down columns and along rows.
    fn patterns(&mut self) {
        let mut found: BTreeMap<(usize, u32, u32), Issue> = BTreeMap::new();
        for down in [true, false] {
            let mut lines: BTreeMap<(usize, u32), Vec<(u32, usize)>> = BTreeMap::new();
            for (index, node) in self.nodes.iter().enumerate() {
                if !node.form.is_empty() {
                    let (line, at) = if down {
                        (node.place.col, node.place.row)
                    } else {
                        (node.place.row, node.place.col)
                    };
                    lines
                        .entry((node.place.sheet, line))
                        .or_default()
                        .push((at, index));
                }
            }
            for ((sheet, line), cells) in &lines {
                let mut by_form: BTreeMap<&str, Vec<(u32, usize)>> = BTreeMap::new();
                for (at, index) in cells {
                    by_form
                        .entry(self.nodes[*index].form.as_str())
                        .or_default()
                        .push((*at, *index));
                }
                for copies in by_form.values() {
                    let gaps: Vec<_> = copies
                        .windows(2)
                        .map(|pair| (pair[0], pair[1].0))
                        .filter(|((first, _), last)| {
                            (2..=MAX_PATTERN_GAP + 1).contains(&(last - first))
                        })
                        .collect();
                    let between: u32 = gaps.iter().map(|((first, _), last)| last - first - 1).sum();
                    // WHY: cells that differ as often as the copies repeat are a layout of their own.
                    if copies.len() < 3 || between as usize * 2 > copies.len() {
                        continue;
                    }
                    for ((first, model), last) in gaps {
                        let places: Vec<Place> = (first + 1..last)
                            .map(|at| {
                                let (row, col) = if down { (at, *line) } else { (*line, at) };
                                Place {
                                    sheet: *sheet,
                                    row,
                                    col,
                                }
                            })
                            .collect();
                        let issues: Option<Vec<Issue>> = places
                            .iter()
                            .map(|place| self.deviation(*place, model))
                            .collect();
                        for (place, issue) in places.iter().zip(issues.unwrap_or_default()) {
                            found
                                .entry((place.sheet, place.row, place.col))
                                .or_insert(issue);
                        }
                    }
                }
            }
        }
        for ((sheet, row, col), issue) in found {
            self.report(Place { sheet, row, col }, issue);
        }
    }

    /// How a cell differs from the copied formula. `None` for text and empty cells.
    fn deviation(&self, place: Place, model: usize) -> Option<Issue> {
        let model = &self.nodes[model];
        let rows = i64::from(place.row) - i64::from(model.place.row);
        let cols = i64::from(place.col) - i64::from(model.place.col);
        let expected = render(&shifted(model.expr.as_ref()?, rows, cols));
        let cell = self.workbook.sheets[place.sheet]
            .cells
            .get(&(place.row, place.col))?;
        match (&cell.formula, &cell.value) {
            _ if cell.in_array => None,
            (Some(_), _) => Some(Issue::InconsistentFormula { expected }),
            (None, CellValue::Number(value)) => Some(Issue::OverwrittenFormula {
                value: *value,
                expected,
            }),
            _ => None,
        }
    }

    fn hidden_inputs(&mut self) {
        let hidden = self.collect_cells(|place, cell| {
            let content = &self.workbook.sheets[place.sheet];
            (cell.formula.is_none()
                && !cell.in_array
                && matches!(cell.value, CellValue::Number(_))
                && (cell.masked || content.is_hidden(place.row, place.col)))
            .then_some(())
        });
        if hidden.is_empty() {
            return;
        }
        let mut found = Vec::new();
        for node in &self.nodes {
            let content = &self.workbook.sheets[node.place.sheet];
            if content.is_hidden(node.place.row, node.place.col) {
                continue;
            }
            let mut inputs = Vec::new();
            let mut total = 0;
            for area in &node.inputs.areas {
                for at in within(&hidden, area) {
                    total += 1;
                    if inputs.len() < MAX_LISTED_INPUTS && !inputs.contains(&at) {
                        inputs.push(at);
                    }
                }
            }
            if total > 0 {
                let inputs = inputs
                    .into_iter()
                    .map(|(sheet, row, col)| self.address(Place { sheet, row, col }))
                    .collect();
                found.push((node.place, Issue::HiddenInput { inputs, total }));
            }
        }
        for (place, issue) in found {
            self.report(place, issue);
        }
    }

    fn omissions(&mut self, resolver: &Resolver<'_>, declared: &Declared) {
        let mut found = Vec::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let Some(expr) = node.expr.as_ref().filter(|_| !node.form.is_empty()) else {
                continue;
            };
            let mut calls = Vec::new();
            expr.walk(&mut |part| {
                if let Expr::Call { name, args } = part {
                    calls.extend(aggregated(name, args));
                }
                true
            });
            for args in calls {
                let areas: Vec<Area> = args
                    .iter()
                    .filter_map(|arg| resolver.direct(arg, node.place))
                    .flatten()
                    .collect();
                for area in &areas {
                    if let Some(omitted) = self.omitted(index, area, &areas, declared) {
                        let issue = Issue::RangeOmission {
                            range: area_address(self.workbook, area),
                            omitted: area_address(self.workbook, &omitted),
                        };
                        found.push((node.place, issue));
                    }
                }
            }
        }
        for (place, issue) in found {
            self.report(place, issue);
        }
    }

    /// Numbers just past either end of a range that look like the numbers inside it.
    fn omitted(
        &self,
        index: usize,
        area: &Area,
        covered: &[Area],
        declared: &Declared,
    ) -> Option<Area> {
        let node = &self.nodes[index];
        let (rows, cols) = (
            area.last_row - area.first_row + 1,
            area.last_col - area.first_col + 1,
        );
        let down = cols == 1 && rows > 1;
        if !down && (rows != 1 || cols < 2) || rows.max(cols) > 1_000_000 {
            return None;
        }
        if self.is_filled_along(index, down) {
            return None;
        }
        let place = |at: u32| Place {
            sheet: area.sheet,
            row: if down { at } else { area.first_row },
            col: if down { area.first_col } else { at },
        };
        let (first, last) = if down {
            (area.first_row, area.last_row)
        } else {
            (area.first_col, area.last_col)
        };
        let is_open = |at: u32| {
            let place = place(at);
            let own = (node.place.sheet, node.place.row, node.place.col);
            own != (place.sheet, place.row, place.col)
                && !covered
                    .iter()
                    .any(|area| area.contains(place.sheet, place.row, place.col))
        };
        let extend = |edge: u32, step: i64| {
            let mut end = edge;
            while let Some(next) = end.checked_add_signed(step as i32) {
                let unit = |at| declared.at(place(at)).map(|used| &used.unit);
                if !is_open(next)
                    || unit(edge) != unit(next)
                    || !self.continues(place(edge), place(next))
                {
                    break;
                }
                end = next;
            }
            (end != edge).then_some(end)
        };
        let span = |from: u32, to: u32| {
            let (from, to) = (place(from), place(to));
            Area {
                sheet: area.sheet,
                first_row: from.row,
                last_row: to.row,
                first_col: from.col,
                last_col: to.col,
            }
        };
        extend(last, 1)
            .map(|end| span(last + 1, end))
            .or_else(|| extend(first, -1).map(|end| span(end, first - 1)))
    }

    /// Whether a neighbour repeats this formula in the same direction as the range runs, as
    /// moving averages and running totals do.
    fn is_filled_along(&self, index: usize, down: bool) -> bool {
        let node = &self.nodes[index];
        let Place { sheet, row, col } = node.place;
        [-1, 1].into_iter().any(|step| {
            let (row, col) = if down {
                (row.checked_add_signed(step), Some(col))
            } else {
                (Some(row), col.checked_add_signed(step))
            };
            row.zip(col)
                .and_then(|(row, col)| self.graph.find(sheet, row, col))
                .is_some_and(|other| self.nodes[other].form == node.form)
        })
    }

    /// Whether `next` holds the same kind of number as the edge of a range beside it.
    fn continues(&self, edge: Place, next: Place) -> bool {
        let form = |place: Place| {
            self.graph
                .find(place.sheet, place.row, place.col)
                .map(|index| self.nodes[index].form.as_str())
        };
        match (form(edge), form(next)) {
            (Some(edge), Some(next)) => !edge.is_empty() && edge == next,
            (None, None) => match (self.value(edge), self.value(next)) {
                (Some(CellValue::Number(edge)), Some(CellValue::Number(next))) => {
                    is_year(*edge) || !is_year(*next)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn units(&mut self, groups: &[Vec<usize>], resolver: &Resolver<'_>, declared: &Declared) {
        let mut computed: BTreeMap<(usize, u32, u32), UnitUse> = BTreeMap::new();
        let mut found = Vec::new();
        for index in groups.iter().flatten() {
            let node = &self.nodes[*index];
            let Some(expr) = &node.expr else {
                continue;
            };
            let place = node.place;
            let mut check = UnitCheck {
                resolver,
                declared,
                computed: &computed,
                mismatches: Vec::new(),
            };
            let measure = check.measure(expr, place);
            let mismatches = check.mismatches;
            for (left, right) in mismatches {
                found.push((place, Issue::UnitMismatch { left, right }));
            }
            let Measure::Known(used) = measure else {
                continue;
            };
            match declared.at(place) {
                Some(stated) if stated.unit != used.unit => {
                    let issue = Issue::ResultUnitMismatch {
                        computed: used,
                        declared: stated.clone(),
                    };
                    found.push((place, issue));
                }
                Some(_) => {}
                None => {
                    let used = UnitUse {
                        unit: used.unit,
                        basis: UnitBasis::Computed,
                    };
                    computed.insert((place.sheet, place.col, place.row), used);
                }
            }
        }
        for (place, issue) in found {
            self.report(place, issue);
        }
    }
}

fn is_year(value: f64) -> bool {
    value.fract() == 0.0 && (1900.0..=2100.0).contains(&value)
}

/// The arguments whose ranges a function adds up, without its option numbers.
fn aggregated<'a>(name: &str, args: &'a [Expr]) -> Option<&'a [Expr]> {
    match name {
        "SUM" | "AVERAGE" | "AVERAGEA" | "COUNT" | "COUNTA" | "MIN" | "MAX" | "MEDIAN"
        | "PRODUCT" | "STDEV" | "STDEV.S" | "STDEV.P" | "VAR" | "VAR.S" | "VAR.P" | "SUMSQ" => {
            Some(args)
        }
        "SUBTOTAL" => args.get(1..),
        "AGGREGATE" => args.get(2..),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// Added, subtracted or standing alone.
    Term,
    /// Multiplied or divided.
    Factor,
    /// An option, a threshold or an index, which is not part of the amount.
    Other,
}

/// Collects the numbers that change the amount a formula gives.
///
/// 0 and 1 are left out, and so are factors that only convert units, such as 1000 or 12.
fn literals(expr: &Expr, context: Context, output: &mut Vec<String>) {
    match expr {
        Expr::Number { value, text } => {
            let converts = [
                7.0, 10.0, 12.0, 24.0, 52.0, 60.0, 100.0, 365.0, 1e3, 3600.0, 1e4, 86_400.0, 1e5,
                1e6, 1e8, 1e9, 1e12,
            ];
            let trivial = [0.0, 1.0].contains(value)
                || (context == Context::Factor && converts.contains(value));
            if context != Context::Other && !trivial && !output.contains(text) {
                output.push(text.clone());
            }
        }
        Expr::Percent(inner) => match (&**inner, context) {
            (_, Context::Other) => {}
            (Expr::Number { value, text }, _) => {
                let text = format!("{text}%");
                if ![0.0, 100.0].contains(value) && !output.contains(&text) {
                    output.push(text);
                }
            }
            _ => literals(inner, context, output),
        },
        Expr::Negate(inner) => literals(inner, context, output),
        Expr::Chain { first, rest } => {
            let context_of = |op: Op| match op {
                Op::Add | Op::Subtract => Context::Term,
                Op::Multiply | Op::Divide => Context::Factor,
                _ => Context::Other,
            };
            literals(first, context_of(rest[0].0), output);
            for (op, part) in rest {
                literals(part, context_of(*op), output);
            }
        }
        Expr::Call { name, args } => match name.as_str() {
            "SUM" | "PRODUCT" | "AVERAGE" | "MIN" | "MAX" => {
                for arg in args {
                    literals(arg, Context::Term, output);
                }
            }
            "ROUND" | "ROUNDUP" | "ROUNDDOWN" | "TRUNC" | "INT" | "ABS" | "MROUND" | "CEILING"
            | "FLOOR" => {
                if let Some(arg) = args.first() {
                    literals(arg, Context::Term, output);
                }
            }
            "INDEX" | "MATCH" | "XMATCH" | "OFFSET" | "INDIRECT" | "ADDRESS" | "CHOOSE"
            | "VLOOKUP" | "HLOOKUP" | "XLOOKUP" | "LOOKUP" | "LEFT" | "RIGHT" | "MID" | "FIND"
            | "SEARCH" | "REPLACE" | "SUBSTITUTE" | "TEXT" | "REPT" | "CHAR" | "DATE" | "TIME"
            | "EDATE" | "EOMONTH" | "WEEKDAY" | "WEEKNUM" | "WORKDAY" | "NETWORKDAYS" | "ROW"
            | "COLUMN" => {}
            _ => {
                for arg in args {
                    literals(arg, Context::Other, output);
                }
            }
        },
        _ => {}
    }
}
