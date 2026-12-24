use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct FsrsLearning;

export_pack!(FsrsLearning);

use fsrs_learning as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    history: Vec<(u32, u8)>,
    retention: f64,
}
impl Pack for FsrsLearning {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if request.action != "schedule" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { history, retention } = input(request)?;
        let invalid = || PackError::invalid("invalid fsrs-learning input");
        let rows = history
            .into_iter()
            .map(|(day, grade)| lib::Review { day, grade })
            .collect::<Vec<_>>();
        Outcome::of(&json!({"result":lib::schedule(&rows,retention).ok_or_else(invalid)?.due}))
    }
}
