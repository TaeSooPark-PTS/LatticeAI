pub fn calculate(function: &str, x: &[f64]) -> Option<Vec<f64>> {
    if x.is_empty() || x.iter().any(|n| !n.is_finite()) {
        return None;
    }
    let sum = || x.iter().sum::<f64>();
    let avg = || sum() / x.len() as f64;
    let result = match (function, x) {
        ("SUM", _) => sum(),
        ("AVERAGE", _) => avg(),
        ("STDEV.S", _) if x.len() > 1 => {
            let m = avg();
            (x.iter().map(|n| (n - m).powi(2)).sum::<f64>() / (x.len() - 1) as f64).sqrt()
        }
        ("PMT", [r, n, p]) if *n > 0. && *r > -1. => {
            if *r == 0. {
                -p / n
            } else {
                p * r / (-n * r.ln_1p()).exp_m1()
            }
        }
        ("NPV", [r, flows @ ..]) if *r > -1. => {
            flows.iter().rev().fold(0., |a, v| (a + v) / (1. + r))
        }
        ("XLOOKUP", [k, pairs @ ..]) if pairs.len() % 2 == 0 => {
            pairs.as_chunks::<2>().0.iter().find(|p| p[0] == *k)?[1]
        }
        ("SORT" | "UNIQUE", _) => {
            let mut v = x.to_vec();
            v.sort_by(f64::total_cmp);
            if function == "UNIQUE" {
                v.dedup()
            }
            return Some(v);
        }
        _ => return None,
    };
    result.is_finite().then_some(vec![result])
}
pub fn sensitivity(f: &str, base: &[f64], axis: usize, values: &[f64]) -> Option<Vec<Vec<f64>>> {
    let mut args = base.to_vec();
    values
        .iter()
        .map(|v| {
            *args.get_mut(axis)? = *v;
            calculate(f, &args)
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        assert_eq!(
            sensitivity("PMT", &[0., 2., 100.], 2, &[10., 20.]).unwrap(),
            [vec![-5.], vec![-10.]]
        );
        assert!((calculate("NPV", &[0.1, 110.]).unwrap()[0] - 100.).abs() < 1e-12);
        assert!(calculate("AVERAGE", &[]).is_none());
    }
}

use ironcalc_base::{cell::CellValue, Model};
pub type Cell = (i32, i32);
pub fn evaluate(inputs: &[(Cell, &str)], outputs: &[Cell]) -> Result<Vec<CellValue>, String> {
    let mut model = Model::new_empty("local", "en", "UTC", "en")?;
    for &((row, col), value) in inputs {
        if !(1..=1048576).contains(&row) || !(1..=16384).contains(&col) {
            return Err("invalid cell".into());
        }
        if value.to_ascii_uppercase().contains("RAND") {
            return Err("volatile input".into());
        }
        model.set_user_input(0, row, col, value.into())?;
    }
    model.evaluate();
    outputs
        .iter()
        .map(|&(r, c)| model.get_cell_value_by_index(0, r, c))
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
                        Some(CellValue::Number(n)) if n.is_finite() => Ok(*n),
                        _ => Err("non numeric result".into()),
                    }
                })
                .collect()
        })
        .collect()
}
#[test]
fn excel() {
    let mut cells = vec![
        ((1, 1), "1"),
        ((2, 1), "2"),
        ((1, 2), "-100"),
        ((2, 2), "110"),
    ];
    let cases = [
        ("=IF(A2>A1,SUM(A1:A2)*2,0)", 6.),
        ("=AVERAGE(A1:A2)", 1.5),
        ("=MIN(A1:A2)+MAX(A1:A2)+COUNT(A1:A2)", 5.),
        ("=INDEX(B1:B2,MATCH(2,A1:A2,0))", 110.),
        ("=VLOOKUP(1,A1:B2,2,FALSE)", -100.),
        ("=SUMIF(A1:A2,\">1\",B1:B2)", 110.),
        ("=NPV(10%,B2)", 100.),
        ("=IRR(B1:B2)", 0.1),
        ("=PMT(0,2,100)", -50.),
        ("=SUMPRODUCT(A1:A2,B1:B2)", 120.),
    ];
    let mut outputs = vec![];
    for (i, (formula, _)) in cases.iter().enumerate() {
        let pos = (i as i32 + 1, 3);
        cells.push((pos, *formula));
        outputs.push(pos)
    }
    for ((f, n), v) in cases.iter().zip(evaluate(&cells, &outputs).unwrap()) {
        assert!(
            matches!(v,CellValue::Number(x) if (x-n).abs()<1e-12),
            "{f} {v:?}"
        )
    }
    assert_eq!(
        table(
            &[((1, 3), "=A1*B1")],
            (1, 3),
            ((1, 1), &[1., 2.]),
            ((1, 2), &[3., 4.])
        )
        .unwrap(),
        [vec![3., 6.], vec![4., 8.]]
    );
}
