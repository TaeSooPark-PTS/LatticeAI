use ironcalc_base::{cell::CellValue, Model};
pub type Cell = (i32, i32);
fn volatile(formula: &str) -> bool {
    use ironcalc_base::expressions::{lexer::util::get_tokens, token::TokenType};
    get_tokens(formula).windows(2).any(|pair| {
        let (TokenType::Ident(name), TokenType::LeftParenthesis) = (&pair[0].token, &pair[1].token)
        else {
            return false;
        };
        matches!(
            name.to_ascii_uppercase().rsplit('.').next(),
            Some("RAND" | "RANDBETWEEN" | "RANDARRAY" | "NOW" | "TODAY")
        )
    })
}
pub fn evaluate(inputs: &[(Cell, &str)], outputs: &[Cell]) -> Result<Vec<CellValue>, String> {
    let mut model = Model::new_empty("local", "en", "UTC", "en")?;
    for &((row, col), value) in inputs {
        if !(1..=1048576).contains(&row) || !(1..=16384).contains(&col) {
            return Err("invalid cell".into());
        }
        if value.strip_prefix(['=', '+', '-']).is_some_and(volatile) {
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
#[test]
fn volatile_calls() {
    for v in ["Brand", "=\"RAND()\""] {
        assert!(evaluate(&[((1, 1), v)], &[]).is_ok());
    }
    for v in ["+NOW()", "-TODAY()", "=_xlfn.RANDARRAY(2)"] {
        assert!(evaluate(&[((1, 1), v)], &[]).is_err());
    }
    for name in ["RAND", "RANDBETWEEN", "RANDARRAY", "now", "TODAY"] {
        assert!(evaluate(&[((1, 1), &format!("=IF(TRUE,{name}(),0)"))], &[]).is_err());
    }
}
