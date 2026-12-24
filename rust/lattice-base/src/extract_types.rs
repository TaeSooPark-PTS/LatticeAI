use lattice_harness_api::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

fn one() -> f64 {
    1.0
}

/// A model that can read concepts out of text, reached through whatever
/// transport its owner chose.
pub trait ExtractionWorker: Send + Sync {
    fn ready(&self) -> BoxFuture<'_, bool>;

    /// The raw reply, or `None` when the worker could not answer.
    fn extract<'a>(&'a self, text: &'a str, kind: &'a str) -> BoxFuture<'a, Option<Value>>;
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ConceptSpec {
    pub text: String,
    pub node_type: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TripleSpec {
    pub subject: String,
    pub object: String,
    pub relation: String,
    #[serde(default = "one")]
    pub weight: f64,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SemanticSpec {
    pub item_type: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub raw: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ExtractReply {
    #[serde(default)]
    pub concepts: Vec<ConceptSpec>,
    #[serde(default)]
    pub triples: Vec<TripleSpec>,
    #[serde(default)]
    pub semantic: Vec<SemanticSpec>,
}

impl ExtractReply {
    pub fn from_json(value: &Value) -> Self {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }
}
