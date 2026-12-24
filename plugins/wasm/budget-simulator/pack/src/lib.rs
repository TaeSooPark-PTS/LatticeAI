use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct BudgetSimulator;

export_pack!(BudgetSimulator);

use budget_simulator as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    opening: i64,
    months: Vec<[i64; 7]>,
}
impl Pack for BudgetSimulator {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action == "ledger" {
            #[derive(Deserialize)]
            struct Journal {
                account: String,
                opening: i64,
                entries: Vec<Vec<(String, i64)>>,
            }
            let Journal {
                account,
                opening,
                entries,
            } = input(request)?;
            let bad = || PackError::invalid("invalid or unbalanced entry");
            if account.trim().is_empty() || entries.is_empty() {
                return Err(bad());
            }
            let mut cash = i128::from(opening);
            let mut result = vec![];
            for lines in entries {
                if lines.len() < 2
                    || lines.iter().any(|v| v.0.trim().is_empty() || v.1 == 0)
                    || lines.iter().map(|v| i128::from(v.1)).sum::<i128>() != 0
                {
                    return Err(bad());
                }
                for (k, v) in lines {
                    if k == account {
                        cash += i128::from(v)
                    }
                }
                result.push(i64::try_from(cash).map_err(|_| bad())?);
            }
            return Outcome::of(&json!({"result":result}));
        }

        if !matches!(request.action.as_str(), "forecast" | "stress") {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { opening, months } = input(request)?;
        let invalid = || PackError::invalid("invalid budget-simulator input");
        let rows = months
            .into_iter()
            .map(
                |[income, fixed, subscriptions, loan, annual_bps, foreign, fx_ppm]| lib::Month {
                    income,
                    fixed,
                    subscriptions,
                    loan,
                    annual_bps,
                    foreign,
                    fx_ppm,
                },
            )
            .collect::<Vec<_>>();
        let f = lib::simulate(opening, &rows).ok_or_else(invalid)?;

        if request.action == "stress" {
            #[derive(Deserialize)]
            struct Scenario {
                from: usize,
                rate_bps: i64,
                fx_ppm: i64,
                income_loss: i64,
            }
            #[derive(Deserialize)]
            struct Comparison {
                scenarios: Vec<Scenario>,
            }
            let data: Comparison = input(request)?;
            let mut result = vec![];
            for s in data.scenarios {
                if s.from >= rows.len() || s.income_loss < 0 {
                    return Err(invalid());
                }
                let mut branch = rows.clone();
                for m in &mut branch[s.from..] {
                    m.income = m.income.checked_sub(s.income_loss).ok_or_else(invalid)?
                }
                let v = lib::stress(
                    opening,
                    &branch,
                    &[lib::Shock {
                        from: s.from,
                        rate_bps: s.rate_bps,
                        fx_ppm: s.fx_ppm,
                        subscriptions: 0,
                    }],
                )
                .ok_or_else(invalid)?;
                result.push(v.balances)
            }
            return Outcome::of(&json!({"result":{"base":f.balances,"scenarios":result}}));
        }
        Outcome::of(&json!({"result":{"balances":f.balances,"runway":f.runway_months}}))
    }
}
