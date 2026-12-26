pub fn calculate(function: &str, x: &[f64]) -> Option<Vec<f64>> {
    if x.is_empty() || x.iter().any(|n| !n.is_finite()) {
        return None;
    }
    let sum = || x.iter().sum::<f64>();
    let avg = || sum() / x.len() as f64;
    let result = match (function.to_ascii_uppercase().as_str(), x) {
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
            if function.eq_ignore_ascii_case("UNIQUE") {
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

#[cfg(any(test, target_arch = "wasm32"))]
mod portable;
#[cfg(target_arch = "wasm32")]
pub use portable::{evaluate, table, Cell, Value};
#[cfg(not(target_arch = "wasm32"))]
mod workbook;
#[cfg(not(target_arch = "wasm32"))]
pub use workbook::{evaluate, table, Cell};
#[cfg(not(target_arch = "wasm32"))]
pub type Value = ironcalc_base::cell::CellValue;
