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
        if request.action != "forecast" {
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
        Outcome::of(&json!({"result":{"balances":f.balances,"runway":f.runway_months}}))
    }
}
