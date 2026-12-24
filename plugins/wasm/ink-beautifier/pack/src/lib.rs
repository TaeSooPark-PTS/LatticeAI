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
        if request.action != "smooth" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { points } = input(request)?;
        let invalid = || PackError::invalid("invalid ink-beautifier input");
        let shape = match lib::smooth(&points).ok_or_else(invalid)? {
            lib::Shape::Line(a, b) => json!({"line":[a,b]}),
            lib::Shape::Arc(a, b, c) => json!({"arc":[a,b,c]}),
            lib::Shape::Arrow(a, b) => json!({"arrow":[a,b]}),
            lib::Shape::Table(a, b) => json!({"table":[a,b]}),
            lib::Shape::Node(a, b) => json!({"node":[a,b]}),
        };
        Outcome::of(&json!({"result":shape}))
    }
}
