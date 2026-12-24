//! What the agent needs from the code that understands office documents.

use serde_json::{Map, Value};

/// A change to a document that waits for a review.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedEdit {
    pub kind: &'static str,
    /// The change as a reviewer reads it.
    pub diff: Vec<String>,
    /// All that is needed to apply exactly this change later.
    pub payload: Map<String, Value>,
}

/// The replacement that `edit_file` asks for.
#[derive(Debug, Clone, Copy)]
pub struct TextEdit<'a> {
    pub path: &'a str,
    pub old: &'a str,
    pub new: &'a str,
    pub all: bool,
}

pub trait DocumentFormats: std::fmt::Debug + Send + Sync {
    /// The fields that `read_document` answers with, or nothing for a format it does not know.
    fn read(&self, name: &str, bytes: &[u8]) -> Option<Result<Map<String, Value>, String>>;

    /// Whether a file of this name can only be changed through [`DocumentFormats::stage`].
    fn is_staged(&self, name: &str) -> bool;

    fn stage(&self, bytes: &[u8], edit: TextEdit<'_>) -> Result<StagedEdit, String>;
}
