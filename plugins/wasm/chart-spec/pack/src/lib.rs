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
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action == "render" {
            let bad = || PackError::invalid("invalid chart");
            let data = if let Some(id) = request.input["document"].as_str() {
                let blob = host.document_open(id, "tables")?;
                serde_json::from_slice(&lattice_pack_sdk::read_all(host, &blob, 16000000)?)
                    .map_err(|_| bad())?
            } else {
                request.input["points"].clone()
            };
            let mut points = vec![];
            let mut warnings = vec![];
            for (index, row) in data.as_array().ok_or_else(bad)?.iter().enumerate() {
                if let (Some(label), Some(value), Some(evidence)) = (
                    row[0].as_str(),
                    row[1].as_f64(),
                    row[2].as_str().filter(|s| !s.trim().is_empty()),
                ) {
                    points.push(lib::Point {
                        label,
                        value,
                        evidence,
                    })
                } else {
                    warnings
                        .push(json!({"index":index,"reason":"invalid point or missing evidence"}))
                }
            }
            let (spec, svg, png) =
                lib::render(&points, request.input["mark"].as_str().ok_or_else(bad)?)
                    .ok_or_else(bad)?;
            return Ok(
                Outcome::of(&json!({"result":spec["data"]["values"],"warnings":warnings}))?
                    .with_file("chart.svg", "image/svg+xml", svg.into_bytes())
                    .with_file("chart.png", "image/png", png),
            );
        }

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
