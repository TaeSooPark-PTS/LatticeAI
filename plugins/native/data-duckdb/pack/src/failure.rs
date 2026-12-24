//! What DuckDB complains about, as errors of a pack.

use lattice_pack_sdk::{ErrorCode, PackError};
use serde_json::Value;

/// Anything that stops a query.
#[derive(Debug)]
pub enum Failure {
    Pack(PackError),
    Duck(duckdb::Error),
}

impl From<PackError> for Failure {
    fn from(error: PackError) -> Self {
        Self::Pack(error)
    }
}

impl From<duckdb::Error> for Failure {
    fn from(error: duckdb::Error) -> Self {
        Self::Duck(error)
    }
}

impl From<Failure> for PackError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Pack(error) => error,
            Failure::Duck(error) => explain(&error),
        }
    }
}

fn explain(error: &duckdb::Error) -> PackError {
    match error {
        duckdb::Error::DuckDBFailure(_, Some(message)) => from_text(message),
        other => PackError::internal(other.to_string()),
    }
}

/// Reads a message of DuckDB, which is JSON when the setting `errors_as_json` is on.
pub fn from_text(message: &str) -> PackError {
    // WHY: a failed preparation puts the kind in front of the JSON as well.
    let json = message.find('{').map_or("", |start| &message[start..]);
    let (kind, text, position) = match serde_json::from_str::<Value>(json) {
        Ok(parts) if parts["exception_type"].is_string() => (
            parts["exception_type"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            parts["exception_message"]
                .as_str()
                .unwrap_or(message)
                .to_string(),
            parts["position"]
                .as_str()
                .and_then(|text| text.parse::<usize>().ok()),
        ),
        _ => match message.split_once(" Error: ") {
            Some((kind, text)) if kind.len() < 40 => (kind.to_string(), text.to_string(), None),
            _ => (String::new(), message.to_string(), None),
        },
    };
    let place = position.map_or(String::new(), |at| format!(" (character {})", at + 1));
    let kind = kind.to_lowercase();
    match kind.as_str() {
        "out of memory" | "object size" => PackError::new(
            ErrorCode::LimitExceeded,
            format!(
                "the query needs more memory than the {} it may use; choose fewer columns or rows",
                crate::engine::MEMORY_LIMIT
            ),
        ),
        "permission" | "autoload" | "missing extension" | "http" | "network" => {
            PackError::denied(format!("SQL may only read the given tables: {text}"))
        }
        "io" if text.contains("disabled") || text.contains("xtension") => {
            PackError::denied(format!("SQL may only read the given tables: {text}"))
        }
        "interrupt" => PackError::new(ErrorCode::Cancelled, "stopped"),
        "internal" | "fatal" | "serialization" => PackError::internal(text),
        "not implemented" => PackError::unsupported(format!("{text}{place}")),
        _ => PackError::invalid(format!("{text}{place}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_messages_by_kind() {
        let code = |text: &str| from_text(text).code;
        assert_eq!(code("Out of Memory Error: x"), ErrorCode::LimitExceeded);
        assert_eq!(code("Permission Error: x"), ErrorCode::Denied);
        assert_eq!(code("INTERRUPT Error: Interrupted!"), ErrorCode::Cancelled);
        assert_eq!(code("Binder Error: no column"), ErrorCode::InvalidInput);
        assert_eq!(code("strange"), ErrorCode::InvalidInput);
        let error = from_text(
            r#"{"exception_type":"Binder","exception_message":"no column x","position":"7"}"#,
        );
        assert_eq!(error.message, "no column x (character 8)");
        let error = from_text(
            r#"Permission Error: {"exception_type":"Permission","exception_message":"no"}"#,
        );
        assert_eq!(error.code, ErrorCode::Denied);
        assert!(error.message.ends_with(": no"), "{}", error.message);
    }
}
