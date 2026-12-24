use std::collections::BTreeMap;
pub type Cell = (i32, i32);
pub enum Value {
    None,
    Number(f64),
    Boolean(bool),
    String(String),
}
fn address(s: &str) -> Option<Cell> {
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
impl Book<'_> {
    fn eval(&mut self, s: &str, depth: usize) -> Option<f64> {
        self.remaining = self.remaining.checked_sub(1)?;
        let s = s.trim();
        if depth > 48 || s.is_empty() || s.len() > 4096 {
            return None;
        }
        if let Ok(n) = s.parse::<f64>() {
            return n.is_finite().then_some(n);
        }
        if let Some(value) = s.strip_suffix('%').and_then(|v| v.parse::<f64>().ok()) {
            return Some(value / 100.);
        }
        for ops in ["+-", "*/"] {
            let mut level = 0;
            for (i, c) in s.char_indices().rev() {
                match c {
                    ')' => level += 1,
                    '(' => level -= 1,
                    _ if level == 0 && i > 0 && ops.contains(c) => {
                        let x = self.eval(&s[..i], depth + 1)?;
                        let y = self.eval(&s[i + 1..], depth + 1)?;
                        let n = match c {
                            '+' => x + y,
                            '-' => x - y,
                            '*' => x * y,
                            _ => x / y,
                        };
                        return n.is_finite().then_some(n);
                    }
                    _ => (),
                }
            }
        }
        if let Some((name, args)) = s.strip_suffix(')').and_then(|v| v.split_once('(')) {
            if name.is_empty() {
                return self.eval(args, depth + 1);
            }
            let mut values = vec![];
            let mut start = 0;
            let mut level = 0;
            for (i, c) in args.char_indices().chain([(args.len(), ',')]) {
                match c {
                    '(' => level += 1,
                    ')' => level -= 1,
                    ',' if level == 0 => {
                        let arg = args[start..i].trim();
                        if let Some((a, b)) = arg.split_once(':').filter(|_| !arg.contains('(')) {
                            let (r, c) = address(a)?;
                            let (rr, cc) = address(b)?;
                            for row in r..=rr {
                                for col in c..=cc {
                                    values.push(self.number((row, col), depth + 1)?)
                                }
                            }
                        } else {
                            values.push(self.eval(arg, depth + 1)?)
                        }
                        start = i + 1
                    }
                    _ => (),
                }
            }
            match name {
                "MIN" => return values.into_iter().reduce(f64::min),
                "MAX" => return values.into_iter().reduce(f64::max),
                "COUNT" => return Some(values.len() as f64),
                _ => return super::calculate(name, &values)?.first().copied(),
            }
        }
        self.number(address(s)?, depth + 1)
    }
    fn number(&mut self, c: Cell, d: usize) -> Option<f64> {
        let v = self.cells.get(&c).copied().unwrap_or("0");
        self.eval(v.strip_prefix('=').unwrap_or(v), d)
    }
}
pub fn evaluate(inputs: &[(Cell, &str)], outputs: &[Cell]) -> Result<Vec<Value>, String> {
    let mut book = Book {
        cells: inputs.iter().copied().collect(),
        remaining: 100000,
    };
    if inputs
        .iter()
        .map(|x| &x.0)
        .chain(outputs)
        .any(|&(r, c)| !(1..=1048576).contains(&r) || !(1..=16384).contains(&c))
    {
        return Err("invalid cell".into());
    }
    outputs
        .iter()
        .map(|c| match book.cells.get(c).copied() {
            None => Ok(Value::None),
            Some("TRUE") => Ok(Value::Boolean(true)),
            Some("FALSE") => Ok(Value::Boolean(false)),
            Some(s) if !s.starts_with('=') && s.parse::<f64>().is_err() => {
                Ok(Value::String(s.into()))
            }
            _ => book
                .number(*c, 0)
                .map(Value::Number)
                .ok_or_else(|| "unsupported or circular formula".into()),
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
