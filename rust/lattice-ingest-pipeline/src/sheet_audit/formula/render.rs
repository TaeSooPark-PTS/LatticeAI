use super::{Axis, Corner, Expr, Op, Reference, MAX_COLS, MAX_ROWS};

/// The letters of a column counted from zero: `0` is `A`.
pub fn column_name(col: u32) -> String {
    let mut letters = Vec::new();
    let mut rest = u64::from(col) + 1;
    while rest > 0 {
        rest -= 1;
        letters.push(char::from(b'A' + (rest % 26) as u8));
        rest /= 26;
    }
    letters.iter().rev().collect()
}

/// Writes the formula in Excel notation, without the leading `=`.
pub fn render(expr: &Expr) -> String {
    let mut output = String::new();
    write(expr, None, &mut output);
    output
}

/// Writes the formula with relative references as distances from the cell that holds it.
///
/// Two cells have the same relative form exactly when one is a filled-in copy of the other.
pub fn relative_form(expr: &Expr, row: u32, col: u32) -> String {
    let mut output = String::new();
    write(expr, Some((row, col)), &mut output);
    output
}

fn moved(axis: Option<Axis>, by: i64, limit: u32) -> Option<Option<Axis>> {
    let Some(axis) = axis.filter(|axis| !axis.absolute) else {
        return Some(axis);
    };
    let at = (i64::from(axis.at) + by).rem_euclid(i64::from(limit));
    Some(Some(Axis {
        at: u32::try_from(at).ok()?,
        absolute: false,
    }))
}

fn moved_corner(corner: &Corner, rows: i64, cols: i64) -> Option<Corner> {
    Some(Corner {
        row: moved(corner.row, rows, MAX_ROWS)?,
        col: moved(corner.col, cols, MAX_COLS)?,
    })
}

/// The formula as it reads after being filled `rows` down and `cols` to the right.
pub fn shifted(expr: &Expr, rows: i64, cols: i64) -> Expr {
    let boxed = |inner: &Expr| Box::new(shifted(inner, rows, cols));
    let all = |parts: &[Expr]| {
        parts
            .iter()
            .map(|part| shifted(part, rows, cols))
            .collect::<Vec<_>>()
    };
    match expr {
        Expr::Reference(reference) => {
            let corners = moved_corner(&reference.first, rows, cols).zip(moved_corner(
                &reference.last,
                rows,
                cols,
            ));
            match corners {
                Some((first, last)) => Expr::Reference(Reference {
                    first,
                    last,
                    ..reference.clone()
                }),
                None => Expr::Error("#REF!".into()),
            }
        }
        Expr::Negate(inner) => Expr::Negate(boxed(inner)),
        Expr::Percent(inner) => Expr::Percent(boxed(inner)),
        Expr::Chain { first, rest } => Expr::Chain {
            first: boxed(first),
            rest: rest
                .iter()
                .map(|(op, part)| (*op, shifted(part, rows, cols)))
                .collect(),
        },
        Expr::Union(parts) => Expr::Union(all(parts)),
        Expr::Call { name, args } => Expr::Call {
            name: name.clone(),
            args: all(args),
        },
        _ => expr.clone(),
    }
}

fn symbol(op: Op) -> &'static str {
    match op {
        Op::Add => "+",
        Op::Subtract => "-",
        Op::Multiply => "*",
        Op::Divide => "/",
        Op::Power => "^",
        Op::Concat => "&",
        Op::Equal => "=",
        Op::NotEqual => "<>",
        Op::Less => "<",
        Op::LessEqual => "<=",
        Op::Greater => ">",
        Op::GreaterEqual => ">=",
        Op::Range => ":",
        Op::Intersect => " ",
    }
}

fn write_axis(axis: Axis, base: Option<u32>, letters: bool, output: &mut String) {
    match base {
        Some(base) if !axis.absolute => {
            let distance = i64::from(axis.at) - i64::from(base);
            output.push_str(&format!("[{distance}]"));
        }
        _ => {
            if axis.absolute {
                output.push('$');
            }
            if letters {
                output.push_str(&column_name(axis.at));
            } else {
                output.push_str(&(u64::from(axis.at) + 1).to_string());
            }
        }
    }
}

fn write_corner(corner: &Corner, base: Option<(u32, u32)>, output: &mut String) {
    if let Some(col) = corner.col {
        write_axis(col, base.map(|base| base.1), true, output);
    }
    if let Some(row) = corner.row {
        write_axis(row, base.map(|base| base.0), false, output);
    }
}

/// A sheet name as a formula writes it, in quotes where it needs them.
pub(in super::super) fn sheet_name(name: &str) -> String {
    let plain = name
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.'))
        && !name.starts_with(|ch: char| ch.is_ascii_digit() || ch == '.');
    if plain {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

fn write_prefix(book: Option<&str>, sheet: Option<&str>, last: Option<&str>, output: &mut String) {
    if book.is_none() && sheet.is_none() {
        return;
    }
    let mut name = book.map(|book| format!("[{book}]")).unwrap_or_default();
    name.push_str(sheet.unwrap_or_default());
    if let Some(last) = last {
        name.push(':');
        name.push_str(last);
    }
    output.push_str(&sheet_name(&name));
    output.push('!');
}

fn write_list(parts: &[Expr], base: Option<(u32, u32)>, output: &mut String) {
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        write(part, base, output);
    }
}

/// How tightly an operator binds. Higher binds first.
fn strength(op: Op) -> u8 {
    match op {
        Op::Concat => 1,
        Op::Add | Op::Subtract => 2,
        Op::Multiply | Op::Divide => 3,
        Op::Power => 4,
        Op::Intersect => 6,
        Op::Range => 7,
        _ => 0,
    }
}

const SIGN: u8 = 5;

fn write_operand(expr: &Expr, outer: u8, base: Option<(u32, u32)>, output: &mut String) {
    let inner = match expr {
        Expr::Chain { rest, .. } => rest.first().map(|(op, _)| strength(*op)),
        _ => None,
    };
    if inner.is_some_and(|inner| inner <= outer) {
        output.push('(');
        write(expr, base, output);
        output.push(')');
    } else {
        write(expr, base, output);
    }
}

fn write(expr: &Expr, base: Option<(u32, u32)>, output: &mut String) {
    match expr {
        Expr::Number { text, .. } => output.push_str(text),
        Expr::Text(text) => {
            output.push('"');
            output.push_str(&text.replace('"', "\"\""));
            output.push('"');
        }
        Expr::Bool(value) => output.push_str(if *value { "TRUE" } else { "FALSE" }),
        Expr::Error(name) => output.push_str(name),
        Expr::Missing => {}
        Expr::Reference(reference) => {
            write_prefix(
                reference.book.as_deref(),
                reference.sheet.as_deref(),
                reference.last_sheet.as_deref(),
                output,
            );
            write_corner(&reference.first, base, output);
            let whole = reference.first.row.is_none() || reference.first.col.is_none();
            if whole || reference.first != reference.last {
                output.push(':');
                write_corner(&reference.last, base, output);
            }
        }
        Expr::Name { book, sheet, name } => {
            write_prefix(book.as_deref(), sheet.as_deref(), None, output);
            output.push_str(name);
        }
        Expr::Table { table, selector } => {
            output.push_str(table);
            output.push('[');
            output.push_str(selector);
            output.push(']');
        }
        Expr::Negate(inner) => {
            output.push('-');
            write_operand(inner, SIGN, base, output);
        }
        Expr::Percent(inner) => {
            if matches!(**inner, Expr::Negate(_)) {
                output.push('(');
                write(inner, base, output);
                output.push(')');
            } else {
                write_operand(inner, SIGN, base, output);
            }
            output.push('%');
        }
        Expr::Chain { first, rest } => {
            let outer = rest.first().map_or(0, |(op, _)| strength(*op));
            write_operand(first, outer, base, output);
            for (op, part) in rest {
                output.push_str(symbol(*op));
                write_operand(part, outer, base, output);
            }
        }
        Expr::Union(parts) => {
            output.push('(');
            write_list(parts, base, output);
            output.push(')');
        }
        Expr::Call { name, args } => {
            output.push_str(name);
            output.push('(');
            write_list(args, base, output);
            output.push(')');
        }
        Expr::Array(rows) => {
            output.push('{');
            for (index, row) in rows.iter().enumerate() {
                if index > 0 {
                    output.push(';');
                }
                write_list(row, base, output);
            }
            output.push('}');
        }
    }
}
