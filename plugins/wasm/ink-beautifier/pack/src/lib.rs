use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct InkBeautifier;

export_pack!(InkBeautifier);

use ink_beautifier as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    points: Vec<[f64; 2]>,
}
impl Pack for InkBeautifier {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if !matches!(request.action.as_str(), "smooth" | "normalize") {
            return Err(PackError::invalid("unknown action"));
        }
        let mut warnings = vec![];
        let points = if request.action == "normalize" {
            let mut points = vec![];
            for (index, p) in request.input["points"]
                .as_array()
                .ok_or_else(|| PackError::invalid("missing points"))?
                .iter()
                .enumerate()
            {
                match serde_json::from_value::<lib::Point>(p.clone()) {
                    Ok(point) => points.push(point),
                    Err(_) => warnings.push(json!({"index":index,"reason":"invalid point"})),
                }
            }
            points
        } else {
            input::<Input>(request)?.points
        };
        let invalid = || PackError::invalid("invalid ink-beautifier input");
        let shape = match (if request.action == "normalize" {
            lib::normalize(&points)
        } else {
            lib::smooth(&points)
        })
        .ok_or_else(invalid)?
        {
            lib::Shape::Line(a, b) => json!({"line":[a,b]}),
            lib::Shape::Arc(a, b, c) => json!({"arc":[a,b,c]}),
            lib::Shape::Arrow(a, b) => json!({"arrow":[a,b]}),
            lib::Shape::Table(a, b) => json!({"table":[a,b]}),
            lib::Shape::Node(a, b) => json!({"node":[a,b]}),
        };
        let mut result = json!({"result":shape});
        if !warnings.is_empty() {
            result["warnings"] = json!(warnings)
        }
        Ok(Outcome::json(result))
    }
}
