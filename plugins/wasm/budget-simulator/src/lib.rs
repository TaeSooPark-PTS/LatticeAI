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
