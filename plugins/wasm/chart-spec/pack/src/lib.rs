use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct ChartSpec;

export_pack!(ChartSpec);

use chart_spec as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    points: Vec<(String, f64, String)>,
    mark: String,
}
impl Pack for ChartSpec {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "vega" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { points, mark } = input(request)?;
        let invalid = || PackError::invalid("invalid chart-spec input");
        let p = points
            .iter()
            .map(|(label, value, evidence)| lib::Point {
                label,
                value: *value,
                evidence,
            })
            .collect::<Vec<_>>();
        Outcome::of(&json!({"result":lib::vega(&p,&mark).ok_or_else(invalid)?}))
    }
}
