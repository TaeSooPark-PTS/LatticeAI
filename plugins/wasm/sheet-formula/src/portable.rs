use std::collections::BTreeMap;
pub type Cell = (i32, i32);
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Number(f64),
    Boolean(bool),
    String(String),
}
fn address(s: &str) -> Option<Cell> {
    let s = s.replace("$", "").to_ascii_uppercase();
    let n = s.find(|c: char| c.is_ascii_digit())?;
    if n == 0 || !s[..n].bytes().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    let col = s[..n].bytes().try_fold(0i32, |v, c| {
        v.checked_mul(26)?
            .checked_add(i32::from(c.checked_sub(b'A')?) + 1)
    })?;
    let row = s[n..].parse().ok()?;
    ((1..=1048576).contains(&row) && (1..=16384).contains(&col)).then_some((row, col))
}
struct Book<'a> {
    cells: BTreeMap<Cell, &'a str>,
    remaining: usize,
}
use Value::{Boolean as B, Number as N, String as S};
type R<T> = Result<T, String>;
fn num(v: &Value) -> R<f64> {
    match v {
        N(n) => Ok(*n),
        Value::None => Ok(0.),
        B(b) => Ok(u8::from(*b).into()),
        _ => Err("expected number".into()),
    }
}
fn display(v: &Value) -> String {
    match v {
        N(n) => n.to_string(),
        S(t) => t.clone(),
        B(b) => b.to_string().to_uppercase(),
        Value::None => String::new(),
    }
}
fn compare(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (N(x), N(y)) => x.partial_cmp(y),
        (S(x), S(y)) => Some(x.to_lowercase().cmp(&y.to_lowercase())),
        (B(x), B(y)) => Some(x.cmp(y)),
        (Value::None, Value::None) => Some(std::cmp::Ordering::Equal),
        _ => None,
    }
}
fn matches_condition(key: &Value, condition: &Value) -> bool {
    let S(text) = condition else {
        return compare(key, condition).is_some_and(|c| c.is_eq());
    };
    let op = [">=", "<=", "<>", ">", "<", "="]
        .into_iter()
        .find(|op| text.starts_with(op))
        .unwrap_or("");
    let value = &text[op.len()..];
    let target = if value.is_empty() && *key == Value::None {
        Value::None
    } else {
        value.parse().map(N).unwrap_or_else(|_| S(value.into()))
    };
    let order = compare(key, &target);
    if op == "<>" {
        return !order.is_some_and(|c| c.is_eq());
    }
    order.is_some_and(|c| match op {
        ">=" => c.is_ge(),
        "<=" => c.is_le(),
        ">" => c.is_gt(),
        "<" => c.is_lt(),
        _ => c.is_eq(),
    })
}
fn width(s: &str) -> Option<usize> {
    if let Some((a, b)) = s.split_once(':') {
        let (_, first) = address(a.trim())?;
        let (_, last) = address(b.trim())?;
        (last >= first).then_some((last - first + 1) as usize)
    } else {
        Some(1)
    }
}
fn split<'a>(s: &'a str, ops: &str) -> Vec<&'a str> {
    let (mut level, mut quoted, mut start) = (0, false, 0);
    let mut parts = vec![];
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted
        }
        if quoted {
            continue;
        }
        match c {
            '(' => level += 1,
            ')' => level -= 1,
            _ if level == 0 && ops.contains(c) => {
                if "+-".contains(c)
                    && s[..i]
                        .trim_end()
                        .ends_with(['+', '-', '*', '/', '^', '(', '=', ',', '<', '>'])
                    || i == 0 && c != ','
                {
                    continue;
                }
                parts.push(s[start..i].trim());
                parts.push(&s[i..i + 1]);
                start = i + 1
            }
            _ => (),
        }
    }
    parts.push(s[start..].trim());
    parts
}
impl Book<'_> {
    fn cell(&mut self, c: Cell, d: usize) -> R<Value> {
        self.remaining = self.remaining.checked_sub(1).ok_or("range limit")?;
        match self.cells.get(&c).copied().unwrap_or("") {
            "" => Ok(Value::None),
            "TRUE" => Ok(B(true)),
            "FALSE" => Ok(B(false)),
            s if s.starts_with('=') => self.eval(&s[1..], d + 1),
            s => Ok(s.parse().map(N).unwrap_or_else(|_| S(s.into()))),
        }
    }
    fn range(&mut self, s: &str, d: usize) -> R<Vec<Value>> {
        if let Some((a, b)) = s.split_once(':').filter(|_| !s.contains(['(', '"'])) {
            let (r, c) = address(a.trim()).ok_or("range")?;
            let (u, v) = address(b.trim()).ok_or("range")?;
            if u < r || v < c {
                return Err("range".into());
            }
            let mut out = vec![];
            for i in r..=u {
                for j in c..=v {
                    out.push(self.cell((i, j), d)?)
                }
            }
            Ok(out)
        } else {
            Ok(vec![self.eval(s, d)?])
        }
    }
    fn eval(&mut self, s: &str, d: usize) -> R<Value> {
        let s = s.trim();
        if d > 48 || s.is_empty() || s.len() > 4096 {
            return Err("invalid or circular formula".into());
        }
        let d = d + 1;
        if let Ok(x) = s.parse::<f64>() {
            return Ok(N(x));
        }
        for ops in ["=<>", "&", "+-", "*/", "^"] {
            let parts = split(s, ops);
            if parts.len() == 1 {
                continue;
            }
            let mut x = self.eval(parts[0], d)?;
            let mut i = 1;
            while i < parts.len() {
                let mut op = parts[i].to_owned();
                if parts[i + 1].is_empty() && i + 3 < parts.len() {
                    op += parts[i + 2];
                    i += 2
                }
                let y = self.eval(parts[i + 1], d)?;
                x = match op.as_str() {
                    "&" => {
                        let mut text = display(&x);
                        text.push_str(&display(&y));
                        if text.len() > 32767 {
                            return Err("text limit".into());
                        }
                        S(text)
                    }
                    "=" => B(x == y),
                    "<>" => B(x != y),
                    _ => {
                        let (a, b) = (num(&x)?, num(&y)?);
                        match op.as_str() {
                            "+" => N(a + b),
                            "-" => N(a - b),
                            "*" => N(a * b),
                            "/" if b != 0. => N(a / b),
                            "^" => N(a.powf(b)),
                            ">" => B(a > b),
                            "<" => B(a < b),
                            ">=" => B(a >= b),
                            "<=" => B(a <= b),
                            _ => return Err("invalid operation".into()),
                        }
                    }
                };
                i += 2
            }
            return Ok(x);
        }
        if let Some(t) = s.strip_prefix('-') {
            return Ok(N(-num(&self.eval(t, d)?)?));
        }
        if let Some(t) = s.strip_suffix('%') {
            return Ok(N(num(&self.eval(t, d)?)? / 100.));
        }
        if let Some(t) = s.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
            return Ok(S(t.replace("\"\"", "\"")));
        }
        if let Some(c) = address(s) {
            return self.cell(c, d);
        }
        if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("false") {
            return Ok(B(s.eq_ignore_ascii_case("true")));
        }
        let (name, args) = s
            .strip_suffix(')')
            .and_then(|s| s.split_once('('))
            .ok_or_else(|| format!("invalid formula {s}"))?;
        let name = name.trim().to_ascii_uppercase();
        let a = split(args, ",").into_iter().step_by(2).collect::<Vec<_>>();
        let bad = || format!("unsupported or invalid function {name}");
        match (name.as_str(), a.as_slice()) {
            ("", [t]) => self.eval(t, d),
            ("IFERROR", [x, f]) => match self.eval(x, d) {
                Ok(N(n)) if !n.is_finite() => self.eval(f, d),
                Err(e) if e == "range limit" || e == "invalid or circular formula" => Err(e),
                Err(_) => self.eval(f, d),
                ok => ok,
            },
            ("ABS", [x]) => Ok(N(num(&self.eval(x, d)?)?.abs())),
            ("NOT", [x]) => Ok(B(num(&self.eval(x, d)?)? == 0.)),
            ("AND" | "OR" | "COUNTA", _) => {
                let mut count = 0;
                let mut truth = name == "AND";
                for arg in a {
                    for v in self.range(arg, d)? {
                        if v == Value::None
                            || (name != "COUNTA" && matches!(v, S(_)) && arg.contains(':'))
                        {
                            continue;
                        }
                        count += 1;
                        match name.as_str() {
                            "AND" => truth &= num(&v)? != 0.,
                            "OR" => truth |= num(&v)? != 0.,
                            _ => (),
                        }
                    }
                }
                if name == "COUNTA" {
                    Ok(N(count as f64))
                } else if count == 0 {
                    Err(bad())
                } else {
                    Ok(B(truth))
                }
            }
            ("COUNTIF", [r, cond]) | ("SUMIF", [r, cond] | [r, cond, _]) => {
                let cond = self.eval(cond, d)?;
                let keys = self.range(r, d)?;
                let values = if let Some(t) = a.get(2) {
                    self.range(t, d)?
                } else {
                    vec![]
                };
                let values = if a.len() == 3 { &values } else { &keys };
                if keys.len() != values.len() {
                    return Err(bad());
                }
                let mut sum = 0.;
                for (k, v) in keys.iter().zip(values) {
                    if matches_condition(k, &cond) {
                        if name == "COUNTIF" {
                            sum += 1.;
                        } else if let N(n) = v {
                            sum += n;
                        }
                    }
                }
                Ok(N(sum))
            }
            ("VLOOKUP", [key, table, col] | [key, table, col, _]) => {
                let key = self.eval(key, d)?;
                let col = num(&self.eval(col, d)?)? as usize;
                let approximate = if let Some(mode) = a.get(3) {
                    num(&self.eval(mode, d)?)? != 0.
                } else {
                    true
                };
                let w = width(table).ok_or_else(bad)?;
                if col == 0 || col > w {
                    return Err(bad());
                }
                let values = self.range(table, d)?;
                let mut result = None;
                for row in values.chunks_exact(w) {
                    if let Some(order) = compare(&row[0], &key) {
                        if !approximate && order.is_eq() {
                            return Ok(row[col - 1].clone());
                        }
                        if approximate && order.is_le() {
                            result = Some(row[col - 1].clone())
                        }
                    }
                }
                result.ok_or_else(bad)
            }
            ("SUMPRODUCT", [first, ..]) => {
                let w = width(first).ok_or_else(bad)?;
                let mut products = vec![];
                for (i, arg) in a.iter().enumerate() {
                    let values = self.range(arg, d)?;
                    if i == 0 {
                        products = vec![1.; values.len()];
                    }
                    if values.len() != products.len() || width(arg) != Some(w) {
                        return Err(bad());
                    }
                    for (product, v) in products.iter_mut().zip(values) {
                        *product *= if let N(n) = v { n } else { 0. };
                    }
                }
                Ok(N(products.iter().sum()))
            }
            ("IF", [c, t, f]) => {
                let yes = num(&self.eval(c, d)?)? != 0.;
                self.eval(if yes { t } else { f }, d)
            }
            ("ROUND" | "ROUNDUP" | "ROUNDDOWN", [x, n]) => {
                let k = 10f64.powf(num(&self.eval(n, d)?)?.trunc());
                let v = num(&self.eval(x, d)?)? * k;
                Ok(N(match name.as_str() {
                    "ROUNDUP" => v.signum() * v.abs().ceil(),
                    "ROUNDDOWN" => v.trunc(),
                    _ => v.round(),
                } / k))
            }
            ("LEFT" | "RIGHT", [t, n]) => {
                let S(text) = self.eval(t, d)? else {
                    return Err(bad());
                };
                let n = num(&self.eval(n, d)?)?;
                if n < 0. {
                    return Err(bad());
                }
                Ok(S(if name == "LEFT" {
                    text.chars().take(n as usize).collect()
                } else {
                    text.chars()
                        .skip(text.chars().count().saturating_sub(n as usize))
                        .collect()
                }))
            }
            ("LOWER" | "UPPER" | "TRIM", [t]) => {
                let S(text) = self.eval(t, d)? else {
                    return Err(bad());
                };
                Ok(S(match name.as_str() {
                    "LOWER" => text.to_lowercase(),
                    "UPPER" => text.to_uppercase(),
                    _ => text
                        .split(' ')
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" "),
                }))
            }
            ("LEN", [t]) => match self.eval(t, d)? {
                S(s) => Ok(N(s.chars().count() as f64)),
                _ => Err(bad()),
            },
            ("DATE", [y, m, day]) => {
                let y = num(&self.eval(y, d)?)?;
                let m = num(&self.eval(m, d)?)?;
                let day = num(&self.eval(day, d)?)?;
                if !(1901. ..=9999.).contains(&y)
                    || !(1. ..=12.).contains(&m)
                    || !(1. ..=31.).contains(&day)
                {
                    return Err(bad());
                }
                let y = y as i32 - i32::from(m < 3.);
                let m = (m as i32 + 9) % 12;
                Ok(N(
                    (365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 - 693900) as f64 + day,
                ))
            }
            ("MATCH", [k, r, "0"]) | ("XLOOKUP", [k, r, _]) => {
                let k = self.eval(k, d)?;
                let i = self
                    .range(r, d)?
                    .iter()
                    .position(|v| *v == k)
                    .ok_or_else(bad)?;
                if name == "MATCH" {
                    Ok(N((i + 1) as f64))
                } else {
                    self.range(a[2], d)?.get(i).cloned().ok_or_else(bad)
                }
            }
            ("INDEX", [r, n]) => {
                let i = num(&self.eval(n, d)?)? as usize;
                self.range(r, d)?
                    .get(i.checked_sub(1).ok_or_else(bad)?)
                    .cloned()
                    .ok_or_else(bad)
            }
            ("SUMIFS", [r, criteria @ ..]) if !criteria.is_empty() && criteria.len() % 2 == 0 => {
                let mut values = self.range(r, d)?;
                for pair in criteria.as_chunks::<2>().0 {
                    let cond = self.eval(pair[1], d)?;
                    let keys = self.range(pair[0], d)?;
                    if keys.len() != values.len() {
                        return Err(bad());
                    }
                    for (v, k) in values.iter_mut().zip(keys) {
                        let hit = matches_condition(&k, &cond);
                        if !hit {
                            *v = Value::None
                        }
                    }
                }
                Ok(N(values
                    .iter()
                    .filter_map(|v| if let N(n) = v { Some(n) } else { None })
                    .sum()))
            }
            ("SUM" | "COUNT" | "MIN" | "MAX" | "AVERAGE" | "NPV" | "PMT" | "STDEV.S", _) => {
                let mut v = vec![];
                for t in a {
                    for x in self.range(t, d)? {
                        if let N(n) = x {
                            v.push(n)
                        }
                    }
                }
                match name.as_str() {
                    "COUNT" => Ok(N(v.len() as f64)),
                    "SUM" => Ok(N(v.iter().sum())),
                    "MIN" => Ok(N(v.into_iter().reduce(f64::min).unwrap_or_default())),
                    "MAX" => Ok(N(v.into_iter().reduce(f64::max).unwrap_or_default())),
                    _ => super::calculate(&name, &v).map(|v| N(v[0])).ok_or_else(bad),
                }
            }
            _ => Err(bad()),
        }
    }
}
pub fn evaluate(inputs: &[(Cell, &str)], outputs: &[Cell]) -> R<Vec<Value>> {
    if inputs
        .iter()
        .map(|x| &x.0)
        .chain(outputs)
        .any(|&(r, c)| !(1..=1048576).contains(&r) || !(1..=16384).contains(&c))
    {
        return Err("invalid cell".into());
    }
    let mut book = Book {
        cells: inputs.iter().copied().collect(),
        remaining: 100000,
    };
    outputs
        .iter()
        .map(|c| {
            book.cell(*c, 0).and_then(|v| {
                if matches!(v,N(n) if !n.is_finite()) {
                    Err("non finite".into())
                } else {
                    Ok(v)
                }
            })
        })
        .collect()
}
pub fn table(
    inputs: &[(Cell, &str)],
    output: Cell,
    x: (Cell, &[f64]),
    y: (Cell, &[f64]),
) -> Result<Vec<Vec<f64>>, String> {
    if x.0 == y.0 {
        return Err("duplicate axis".into());
    }
    y.1.iter()
        .map(|b| {
            x.1.iter()
                .map(|a| {
                    let (ax, by) = (a.to_string(), b.to_string());
                    let mut cells = inputs.to_vec();
                    cells.extend([(x.0, ax.as_str()), (y.0, by.as_str())]);
                    match evaluate(&cells, &[output])?.first() {
                        Some(Value::Number(n)) if n.is_finite() => Ok(*n),
                        _ => Err("non numeric result".into()),
                    }
                })
                .collect()
        })
        .collect()
}
#[test]
fn parity() {
    for fixture in [
        include_str!("../pack/cases/parity.json"),
        include_str!("../pack/cases/common.json"),
    ] {
        let data: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let raw: Vec<(Cell, String)> =
            serde_json::from_value(data["input"]["cells"].clone()).unwrap();
        let cells = raw
            .iter()
            .map(|(c, t)| (*c, t.as_str()))
            .collect::<Vec<_>>();
        let out: Vec<Cell> = serde_json::from_value(data["input"]["outputs"].clone()).unwrap();
        let expected: Vec<serde_json::Value> =
            serde_json::from_value(data["expect"]["output"]["result"].clone()).unwrap();
        let iron = super::evaluate(&cells, &out).unwrap();
        for ((c, n), v) in out.iter().zip(expected).zip(iron) {
            let expected = match n {
                serde_json::Value::String(s) => S(s),
                serde_json::Value::Bool(b) => B(b),
                n => N(n.as_f64().unwrap()),
            };
            let reference = match v {
                super::Value::Number(x) => N(x),
                super::Value::String(t) => S(t),
                super::Value::Boolean(b) => B(b),
                _ => panic!("{c:?}"),
            };
            assert_eq!(
                evaluate(&cells, &[*c]).unwrap(),
                std::slice::from_ref(&expected),
                "{c:?}"
            );
            assert_eq!(reference, expected, "{c:?}");
        }
    }
    assert!(evaluate(&[((1, 1), "=UNKNOWN(1)")], &[(1, 1)])
        .unwrap_err()
        .contains("UNKNOWN"));
    assert_eq!(
        table(
            &[((1, 3), "=A1*B1")],
            (1, 3),
            ((1, 1), &[2.]),
            ((1, 2), &[3.])
        )
        .unwrap(),
        [vec![6.]]
    );
}
