//! Small helpers for texts.

use crate::model::Any;

/// At most this many characters, with `…` where something is missing.
pub fn short(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        None => text.to_string(),
        Some((end, _)) => format!("{}…", &text[..end]),
    }
}

/// The first line with something on it.
pub fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// Bytes as a text when they are one. Otherwise only their number is kept, since what cannot be
/// read cannot be searched for secrets either.
pub fn bytes(bytes: &[u8]) -> Any {
    match std::str::from_utf8(bytes) {
        Ok(text) => Any::Text(text.to_string()),
        Err(_) => Any::Text(format!("[{} bytes]", bytes.len())),
    }
}
