use super::compare::{is_percent, report, Outcome};
use super::eval::Quantity;
use super::lexer::{tokenize, Literal, Operator, Token, TokenKind};
use super::ratio::Ratio;
use super::{ClaimKind, Finding, Reason, Verdict};

type Cell = (usize, usize);

const TOTAL_LABELS: &[&str] = &[
    "합계",
    "총계",
    "계",
    "합",
    "총합",
    "총합계",
    "total",
    "sum",
    "grand total",
];
const NOT_ADDITIVE: &[&str] = &[
    "평균", "단가", "율", "률", "연도", "순위", "average", "avg", "mean", "rate", "price", "year",
    "rank",
];

fn cells(line: &str, offset: usize) -> Option<Vec<Cell>> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|')?.strip_suffix('|')?;
    let mut at = offset + (line.len() - line.trim_start().len()) + 1;
    Some(
        inner
            .split('|')
            .map(|cell| {
                let start = at + (cell.len() - cell.trim_start().len());
                at += cell.len() + 1;
                (start, start + cell.trim().len())
            })
            .collect(),
    )
}

fn label(text: &str, cell: Cell) -> String {
    text[cell.0..cell.1]
        .trim_matches(|ch: char| ch == '*' || ch.is_whitespace())
        .to_lowercase()
}

enum Entry {
    Blank,
    Amount(Box<Literal>),
    Other,
}

fn entry(text: &str, cell: Cell) -> Entry {
    let mut tokens: Vec<Token> = tokenize(&text[cell.0..cell.1]);
    let mut negative = false;
    match tokens.as_slice() {
        [] => return Entry::Blank,
        [only] if matches!(only.kind, TokenKind::Operator(Operator::Subtract)) => {
            return Entry::Blank;
        }
        [open, _, close]
            if matches!(open.kind, TokenKind::Open) && matches!(close.kind, TokenKind::Close) =>
        {
            negative = true;
            tokens.remove(0);
            tokens.pop();
        }
        [sign, _] if matches!(sign.kind, TokenKind::Operator(Operator::Subtract)) => {
            negative = true;
            tokens.remove(0);
        }
        _ => {}
    }
    let [Token {
        kind: TokenKind::Literal(literal),
        ..
    }] = tokens.as_slice()
    else {
        return Entry::Other;
    };
    let mut literal = literal.clone();
    if negative {
        match literal.value.neg() {
            Some(value) => literal.value = value,
            None => return Entry::Other,
        }
    }
    Entry::Amount(literal)
}

/// Units may appear in the header or on some rows only. One shared unit is then dropped.
fn share_unit(items: &mut [Literal], total: &mut Literal) {
    let mut symbols = items
        .iter()
        .chain(std::iter::once(&*total))
        .map(|literal| literal.unit.as_ref().map(|unit| unit.symbol.clone()));
    let some_missing = symbols.clone().any(|symbol| symbol.is_none());
    let first = symbols.clone().flatten().next();
    let single = symbols.all(|symbol| symbol.is_none() || symbol == first);
    if some_missing && single {
        for literal in items.iter_mut().chain(std::iter::once(total)) {
            literal.unit = None;
        }
    }
}

fn compare_total(items: &[Literal], total: &Literal) -> Result<Outcome, Reason> {
    let stated = Quantity::of(total)?;
    let mut sum = Ratio::ZERO;
    let mut slack = stated_slack(total)?;
    let mut rounded = false;
    for item in items {
        let quantity = Quantity::of(item)?;
        if quantity.dimension != stated.dimension {
            return Err(Reason::DimensionMismatch {
                left: quantity.dimension.to_string(),
                right: stated.dimension.to_string(),
            });
        }
        sum = sum.add(quantity.value).ok_or(Reason::Overflow)?;
        slack = slack.add(stated_slack(item)?).ok_or(Reason::Overflow)?;
        rounded |= !item.step.is_integer() || item.step != total.step;
    }
    let expected = total
        .unit
        .as_ref()
        .map_or(Some(sum), |unit| sum.div(unit.factor))
        .and_then(report);
    let difference = sum
        .sub(stated.value)
        .and_then(Ratio::abs)
        .ok_or(Reason::Overflow)?;
    let explained = difference.compare(slack).ok_or(Reason::Overflow)?.is_le();
    let (verdict, reason) = if difference.is_zero() {
        (Verdict::Verified, None)
    } else if explained && (rounded || is_percent(total)) {
        (Verdict::Undecided, Some(Reason::Rounding))
    } else {
        (Verdict::Wrong, None)
    };
    Ok(Outcome {
        verdict,
        reason,
        expected,
    })
}

fn stated_slack(literal: &Literal) -> Result<Ratio, Reason> {
    let factor = literal.unit.as_ref().map_or(Ratio::ONE, |unit| unit.factor);
    literal
        .step
        .mul(factor)
        .and_then(|step| step.div(Ratio::integer(2)))
        .ok_or(Reason::Overflow)
}

fn check_table(text: &str, rows: &[Vec<Cell>], findings: &mut Vec<Finding>) {
    let [header, separator, body @ ..] = rows else {
        return;
    };
    let is_separator = separator.iter().all(|cell| {
        let mark = &text[cell.0..cell.1];
        mark.contains('-') && mark.chars().all(|ch| matches!(ch, '-' | ':'))
    });
    let named = |row: &[Cell], names: &[&str]| {
        row.first()
            .is_some_and(|cell| names.contains(&label(text, *cell).as_str()))
    };
    let total_at = body.iter().position(|row| named(row, TOTAL_LABELS));
    let Some(total_at) = total_at.filter(|at| *at >= 2 && is_separator) else {
        return;
    };
    let items: Vec<&Vec<Cell>> = body[..total_at]
        .iter()
        .filter(|row| !named(row, &["소계", "subtotal"]))
        .collect();
    for (column, heading) in header.iter().enumerate().skip(1) {
        let title = label(text, *heading);
        if NOT_ADDITIVE.iter().any(|word| title.contains(word)) {
            continue;
        }
        let Some(cell) = body[total_at].get(column) else {
            continue;
        };
        let Entry::Amount(mut total) = entry(text, *cell) else {
            continue;
        };
        if is_percent(&total) && total.value != Ratio::integer(100) {
            continue;
        }
        let mut amounts = Vec::new();
        let mut readable = true;
        for row in &items {
            match row
                .get(column)
                .map_or(Entry::Blank, |cell| entry(text, *cell))
            {
                Entry::Amount(literal) => amounts.push(*literal),
                Entry::Blank => {}
                Entry::Other => readable = false,
            }
        }
        if amounts.len() < 2 {
            continue;
        }
        let stated = total.clone();
        share_unit(&mut amounts, &mut total);
        let outcome = if readable {
            compare_total(&amounts, &total).unwrap_or_else(Outcome::failed)
        } else {
            Outcome::failed(Reason::Unsupported)
        };
        findings.push(outcome.finding(ClaimKind::Total, text, *cell, 0, Some(&stated)));
    }
}

/// Whether `line` is the row of a table that states its totals.
pub fn is_total_row(line: &str) -> bool {
    cells(line, 0).is_some_and(|row| {
        row.first()
            .is_some_and(|cell| TOTAL_LABELS.contains(&label(line, *cell).as_str()))
    })
}

/// Checks the total row of every Markdown table in `text`.
pub fn check_tables(text: &str, findings: &mut Vec<Finding>) {
    let mut rows = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        match cells(line, offset) {
            Some(row) => rows.push(row),
            None => check_table(text, &std::mem::take(&mut rows), findings),
        }
        offset += line.len();
    }
    check_table(text, &rows, findings);
}
