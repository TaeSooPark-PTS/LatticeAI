#[derive(Clone)]
pub struct Month {
    pub income: i64,
    pub fixed: i64,
    pub subscriptions: i64,
    pub loan: i64,
    pub annual_bps: i64,
    pub foreign: i64,
    pub fx_ppm: i64,
}
pub struct Forecast {
    pub balances: Vec<i64>,
    pub runway_months: usize,
}
pub fn simulate(opening: i64, months: &[Month]) -> Option<Forecast> {
    let mut cash = i128::from(opening);
    let mut balances = vec![];
    for m in months {
        if m.fx_ppm < 0 {
            return None;
        }
        let interest = i128::from(m.loan) * i128::from(m.annual_bps) / 120000;
        let fx = i128::from(m.foreign) * i128::from(m.fx_ppm) / 1000000;
        cash += i128::from(m.income)
            - i128::from(m.fixed)
            - i128::from(m.subscriptions)
            - interest
            - fx;
        balances.push(i64::try_from(cash).ok()?);
    }
    let runway_months = if opening <= 0 {
        0
    } else {
        balances.iter().take_while(|b| **b > 0).count()
    };
    Some(Forecast {
        balances,
        runway_months,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let m = Month {
            income: 0,
            fixed: 10,
            subscriptions: 2,
            loan: 1000,
            annual_bps: 1200,
            foreign: 20,
            fx_ppm: 1500000,
        };
        let f = simulate(50, &[m]).unwrap();
        assert_eq!(f.balances, [-2]);
        assert_eq!(f.runway_months, 0);
    }
}

pub struct Shock {
    pub from: usize,
    pub rate_bps: i64,
    pub fx_ppm: i64,
    pub subscriptions: i64,
}
pub fn stress(opening: i64, months: &[Month], shocks: &[Shock]) -> Option<Forecast> {
    let mut branch = months.to_vec();
    for shock in shocks {
        for m in branch.get_mut(shock.from..)? {
            m.annual_bps = m.annual_bps.checked_add(shock.rate_bps)?;
            m.fx_ppm = m.fx_ppm.checked_add(shock.fx_ppm)?;
            m.subscriptions = m.subscriptions.checked_add(shock.subscriptions)?;
            if m.subscriptions < 0 {
                return None;
            }
        }
    }
    simulate(opening, &branch)
}
#[test]
fn scenario() {
    let months = vec![
        Month {
            income: 0,
            fixed: 0,
            subscriptions: 0,
            loan: 120000,
            annual_bps: 0,
            foreign: 100,
            fx_ppm: 1000000
        };
        2
    ];
    let f = stress(
        300,
        &months,
        &[Shock {
            from: 1,
            rate_bps: 50,
            fx_ppm: 500000,
            subscriptions: 1,
        }],
    )
    .unwrap();
    assert_eq!(f.balances, [200, -1]);
    assert_eq!(f.runway_months, 1);
    assert_eq!(simulate(300, &months).unwrap().balances, [200, 100]);
}
