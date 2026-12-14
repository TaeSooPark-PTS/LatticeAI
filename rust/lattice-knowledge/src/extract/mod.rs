pub mod concepts;
pub mod llm;
pub mod node_type;
pub mod normalize;
mod triples;

use serde_json::{json, Map, Value};

use lattice_base::extract_types::{ConceptSpec, ExtractReply};
use lattice_base::inference::worker::WorkerSeamClient;

#[derive(Debug, Clone, Copy)]
pub enum ExtractKind {
    Message,
    Document,
}

impl ExtractKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Document => "document",
        }
    }

    pub fn limit(self) -> usize {
        match self {
            Self::Message => 12,
            Self::Document => 15,
        }
    }
}

#[derive(Default)]
pub struct Extraction {
    pub reply: ExtractReply,
    pub source: Option<&'static str>,
    pub fallback_reason: Option<&'static str>,
}

impl Extraction {
    pub fn record(&self, metadata: &mut Map<String, Value>) {
        if let Some(source) = self.source {
            metadata.insert("extractor".into(), Value::from(source));
        }
        if let Some(reason) = self.fallback_reason {
            metadata.insert("extractor_fallback_reason".into(), Value::from(reason));
        }
    }
}

pub struct Extractor<'a> {
    worker: Option<&'a WorkerSeamClient>,
}

impl<'a> Extractor<'a> {
    pub fn new(worker: Option<&'a WorkerSeamClient>) -> Self {
        Self { worker }
    }

    pub fn rules(text: &str, kind: ExtractKind) -> ExtractReply {
        let terms = concepts::native_concepts(text, kind.limit());
        let triples = triples::extract_triples(text, &terms, 20);
        let concepts = terms
            .into_iter()
            .map(|text_term| {
                let node_type = node_type::classify_node_type(&text_term, text).into();
                ConceptSpec {
                    text: text_term,
                    node_type,
                }
            })
            .collect();
        ExtractReply {
            concepts,
            triples,
            semantic: triples::semantic_items(text),
        }
    }

    pub async fn extract(&self, text: &str, kind: ExtractKind) -> Extraction {
        if text.trim().is_empty() {
            return Extraction::default();
        }
        let mut fallback_reason = None;
        if let Some(worker) = self.worker {
            if worker.capabilities().await.llm_extraction_ready {
                match worker
                    .post_idempotent_compute(
                        "/worker/extract",
                        &json!({"text": text, "kind": kind.name()}),
                    )
                    .await
                {
                    Ok(payload) => {
                        if let Some(reply) = decode_llm_reply(payload, kind) {
                            return Extraction {
                                reply,
                                source: Some("llm-worker"),
                                fallback_reason: None,
                            };
                        }
                        fallback_reason = Some("invalid_worker_reply");
                    }
                    Err(_) => {
                        fallback_reason = Some("worker_error");
                    }
                }
            } else {
                fallback_reason = Some("worker_unavailable");
            }
        }
        Extraction {
            reply: Self::rules(text, kind),
            source: Some("rules-native"),
            fallback_reason,
        }
    }
}

fn decode_llm_reply(payload: Value, kind: ExtractKind) -> Option<ExtractReply> {
    for key in ["concepts", "triples", "semantic"] {
        payload.get(key)?.as_array()?;
    }
    let mut reply: ExtractReply = serde_json::from_value(payload).ok()?;
    reply.concepts.truncate(kind.limit());
    reply.triples.truncate(20);
    (!reply.concepts.is_empty()
        && reply
            .concepts
            .iter()
            .all(|value| !value.text.trim().is_empty() && !value.node_type.trim().is_empty())
        && reply.triples.iter().all(|value| {
            !value.subject.trim().is_empty()
                && !value.object.trim().is_empty()
                && !value.relation.trim().is_empty()
        })
        && reply
            .semantic
            .iter()
            .all(|value| !value.item_type.trim().is_empty() && !value.title.trim().is_empty()))
    .then_some(reply)
}

fn build(pattern: &str) -> fancy_regex::Regex {
    fancy_regex::Regex::new(pattern).expect("extraction pattern must compile")
}
