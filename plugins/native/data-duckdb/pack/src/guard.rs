//! Lets one `SELECT` through and nothing else.
//!
//! The locked settings already keep SQL away from files and the network. This check keeps it from
//! changing the loaded tables, which later queries rely on, and answers other statements with a
//! reason. DuckDB itself parses the text, so there is no second idea of what SQL means.

use duckdb::Connection;
use lattice_pack_sdk::{PackError, PackResult};
use serde_json::Value;

use crate::failure::Failure;

pub fn check(connection: &Connection, sql: &str) -> Result<(), Failure> {
    let parsed: String = connection.query_row(
        "SELECT json_serialize_sql(?::VARCHAR)::VARCHAR",
        [sql],
        |row| row.get(0),
    )?;
    verdict(&parsed).map_err(|error| error.at("/sql").into())
}

fn verdict(parsed: &str) -> PackResult<()> {
    let parsed: Value =
        serde_json::from_str(parsed).map_err(|error| PackError::internal(error.to_string()))?;
    if parsed["error"] != Value::Bool(false) {
        let text = parsed["error_message"].as_str().unwrap_or("unreadable SQL");
        return Err(if parsed["error_type"] == "parser" {
            let place = parsed["position"]
                .as_str()
                .and_then(|at| at.parse::<usize>().ok())
                .map_or(String::new(), |at| format!(" (character {})", at + 1));
            PackError::invalid(format!("{text}{place}"))
        } else {
            PackError::denied("only one SELECT statement can run here")
        });
    }
    match parsed["statements"].as_array().map_or(0, Vec::len) {
        0 => Err(PackError::invalid("there is no statement")),
        1 => Ok(()),
        _ => Err(PackError::denied("only one SELECT statement can run here")),
    }
}
