use lattice_harness_api::BoxFuture;
use serde_json::Value;

/// A model that can read concepts out of text, reached through whatever
/// transport its owner chose.
pub trait ExtractionWorker: Send + Sync {
    fn ready(&self) -> BoxFuture<'_, bool>;

    /// The raw reply, or `None` when the worker could not answer.
    fn extract<'a>(&'a self, text: &'a str, kind: &'a str) -> BoxFuture<'a, Option<Value>>;
}
