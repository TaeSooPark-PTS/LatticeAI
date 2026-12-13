pub mod audit;
pub mod audit_sqlite;
pub mod org_policy;

use lattice_pycompat::pyjson::OrderedMap;
use serde_json::{json, Value};

pub use audit::*;

pub(crate) fn json_from_ordered(map: &OrderedMap) -> Value {
    serde_json::to_value(map).unwrap_or(json!({}))
}

pub(crate) fn value_as_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn now_iso() -> String {
    format!("{}+00:00", lattice_pycompat::pytime::now_iso())
}
