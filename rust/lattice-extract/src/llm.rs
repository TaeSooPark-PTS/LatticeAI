use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use super::{node_type, normalize, triples, ExtractKind};
use lattice_base::extract_types::{ConceptSpec, ExtractReply, TripleSpec};

pub const LLM_EXTRACTION_ENV: &str = "LATTICEAI_LLM_EXTRACTION";
pub const VERB_EDGE_WEIGHT: f64 = 1.0;
pub const COOCCURRENCE_EDGE_WEIGHT: f64 = 0.35;
pub const DEFAULT_RELATION: &str = "관련됨";
pub const TEXT_WINDOW: usize = 3000;
pub const TRIPLE_LIMIT: usize = 20;
pub const CONCEPT_HINTS: usize = 15;
pub const EVIDENCE_CHARS: usize = 240;
pub const CONCEPT_MAX_TOKENS: u32 = 1024;
pub const TRIPLE_MAX_TOKENS: u32 = 2048;
pub const EXTRACTION_TEMPERATURE: f32 = 0.1;

pub type CompletionFuture<'a> = Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;

pub trait LlmCompleter: Send + Sync {
    fn ready(&self) -> bool;
    fn complete<'a>(
        &'a self,
        prompt: String,
        max_tokens: u32,
        temperature: f32,
    ) -> CompletionFuture<'a>;
}

pub fn enabled(raw: Option<&str>) -> bool {
    matches!(
        raw.unwrap_or("true").trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes"
    )
}

fn window(text: &str) -> String {
    text.chars().take(TEXT_WINDOW).collect()
}

pub fn concept_prompt(text: &str, limit: usize) -> String {
    format!(
        "Extract the key concepts from the following text.\n\
Return ONLY a JSON array of objects, each with \"concept\" (string) and \"importance\" (float 0-1).\n\
Extract up to {limit} concepts. Focus on named entities, technical terms, and domain-specific nouns.\n\
Do NOT include common words, stop words, or generic terms.\n\
\n\
Text:\n\
{}\n\
\n\
JSON:",
        window(text)
    )
}

pub fn triple_prompt(text: &str, concepts: &[String], limit: usize) -> String {
    let hints: Vec<&str> = concepts
        .iter()
        .take(CONCEPT_HINTS)
        .map(String::as_str)
        .collect();
    format!(
        "Extract relationship triples from the following text.\n\
Return ONLY a JSON array of objects, each with:\n\
- \"subject\": source concept (string)\n\
- \"relation\": relationship verb (string, Korean or English)\n\
- \"object\": target concept (string)\n\
- \"evidence\": the sentence supporting this triple (string, max 240 chars)\n\
- \"confidence\": how confident you are (float 0-1)\n\
\n\
Extract up to {limit} triples. Focus on meaningful semantic relationships.\n\
\n\
Text:\n\
{}\n\
\n\
Concepts already identified: {}\n\
\n\
JSON:",
        window(text),
        hints.join(", ")
    )
}

pub fn strip_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if !trimmed.starts_with("```") {
        return trimmed;
    }
    let mut body = &trimmed[3..];
    if let Some(rest) = body.strip_prefix("json") {
        body = rest;
    }
    let body = body.trim_start();
    let body = body.strip_suffix("```").map_or(body, str::trim_end);
    body
}

fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

fn py_float(value: Option<&Value>, default: f64) -> Option<f64> {
    match value {
        None => Some(default),
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::Bool(flag)) => Some(if *flag { 1.0 } else { 0.0 }),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        Some(_) => None,
    }
}

pub fn parse_concepts(raw: &str, limit: usize) -> Option<Vec<String>> {
    let parsed: Value = serde_json::from_str(strip_fences(raw)).ok()?;
    let items = parsed.as_array()?;
    let concepts: Vec<String> = items
        .iter()
        .take(limit)
        .filter_map(|item| match item {
            Value::String(text) => Some(text.clone()),
            Value::Object(map) => map
                .get("concept")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        })
        .collect();
    (!concepts.is_empty()).then_some(concepts)
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

pub fn parse_triples(raw: &str, limit: usize) -> Option<Vec<TripleSpec>> {
    let parsed: Value = serde_json::from_str(strip_fences(raw)).ok()?;
    let items = parsed.as_array()?;
    let mut out = Vec::new();
    for item in items.iter().take(limit) {
        let Some(map) = item.as_object() else {
            continue;
        };
        let (Some(subject), Some(object)) = (map.get("subject"), map.get("object")) else {
            continue;
        };
        let relation = map
            .get("relation")
            .map(py_str)
            .unwrap_or_else(|| DEFAULT_RELATION.to_string());
        let evidence: String = map
            .get("evidence")
            .map(py_str)
            .unwrap_or_default()
            .chars()
            .take(EVIDENCE_CHARS)
            .collect();
        let confidence = py_float(map.get("confidence"), 0.8)?;
        let semantic = !evidence.is_empty() && relation != DEFAULT_RELATION;
        let base = if semantic {
            VERB_EDGE_WEIGHT
        } else {
            COOCCURRENCE_EDGE_WEIGHT
        };
        out.push(TripleSpec {
            subject: py_str(subject),
            object: py_str(object),
            relation,
            weight: round4(base * confidence.clamp(0.1, 1.0)),
            context: evidence,
            evidence: if semantic { "verb" } else { "cooccurrence" }.into(),
            confidence: Some(confidence),
        });
    }
    (!out.is_empty() || items.is_empty()).then_some(out)
}

pub fn format_reply(text: &str, concepts: Vec<String>, triples: Vec<TripleSpec>) -> ExtractReply {
    ExtractReply {
        concepts: concepts
            .into_iter()
            .map(|concept| ConceptSpec {
                node_type: node_type::classify_node_type(&concept, text).into(),
                text: concept,
            })
            .collect(),
        triples,
        semantic: triples::semantic_items(text),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmExtractError {
    Unavailable,
    Empty,
}

pub async fn llm_extract(
    completer: &dyn LlmCompleter,
    text: &str,
    kind: ExtractKind,
) -> Result<ExtractReply, LlmExtractError> {
    if !completer.ready() {
        return Err(LlmExtractError::Unavailable);
    }
    let limit = kind.limit();
    let raw = completer
        .complete(
            concept_prompt(text, limit),
            CONCEPT_MAX_TOKENS,
            EXTRACTION_TEMPERATURE,
        )
        .await
        .map_err(|_| LlmExtractError::Unavailable)?;
    let mut concepts =
        normalize::merge_entity_aliases(parse_concepts(&raw, limit).unwrap_or_default(), text);
    concepts.truncate(limit);
    if concepts.is_empty() {
        return Err(LlmExtractError::Empty);
    }
    let raw = completer
        .complete(
            triple_prompt(text, &concepts, TRIPLE_LIMIT),
            TRIPLE_MAX_TOKENS,
            EXTRACTION_TEMPERATURE,
        )
        .await
        .map_err(|_| LlmExtractError::Unavailable)?;
    let triples = parse_triples(&raw, TRIPLE_LIMIT).ok_or(LlmExtractError::Unavailable)?;
    Ok(format_reply(text, concepts, triples))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Scripted {
        replies: Mutex<Vec<String>>,
        prompts: Mutex<Vec<String>>,
    }

    impl LlmCompleter for Scripted {
        fn ready(&self) -> bool {
            true
        }

        fn complete<'a>(&'a self, prompt: String, _max: u32, _t: f32) -> CompletionFuture<'a> {
            self.prompts.lock().expect("lock").push(prompt);
            let reply = self.replies.lock().expect("lock").remove(0);
            Box::pin(async move { Ok(reply) })
        }
    }

    #[test]
    fn fences_and_json_tags_are_stripped() {
        assert_eq!(strip_fences("```json\n[1]\n```"), "[1]");
        assert_eq!(strip_fences("  ```\n[2]```  "), "[2]");
        assert_eq!(strip_fences("[3]"), "[3]");
    }

    #[test]
    fn concepts_accept_objects_and_strings_up_to_the_limit() {
        let raw = r#"[{"concept":"Rust","importance":0.9},"Lattice",{"other":1},3,"Extra"]"#;
        assert_eq!(
            parse_concepts(raw, 4),
            Some(vec!["Rust".into(), "Lattice".into()])
        );
        assert_eq!(parse_concepts("[]", 4), None);
        assert_eq!(parse_concepts("not json", 4), None);
        assert_eq!(parse_concepts("{\"concept\":\"x\"}", 4), None);
    }

    #[test]
    fn triples_mirror_the_python_weighting_and_defaults() {
        let raw = r#"[
            {"subject":"Rust","relation":"powers","object":"Lattice","evidence":"Rust powers Lattice.","confidence":0.5},
            {"subject":"A","object":"B"},
            {"subject":1,"object":true,"relation":"관련됨","evidence":"x","confidence":"0.05"},
            {"object":"missing subject"}
        ]"#;
        let triples = parse_triples(raw, 20).expect("triples");
        assert_eq!(triples.len(), 3);
        assert_eq!(triples[0].evidence, "verb");
        assert_eq!(triples[0].weight, 0.5);
        assert_eq!(triples[0].context, "Rust powers Lattice.");
        assert_eq!(triples[1].relation, DEFAULT_RELATION);
        assert_eq!(triples[1].evidence, "cooccurrence");
        assert_eq!(triples[1].weight, 0.28);
        assert_eq!(triples[1].confidence, Some(0.8));
        assert_eq!(triples[2].subject, "1");
        assert_eq!(triples[2].object, "True");
        assert_eq!(triples[2].weight, 0.035);
        assert!(parse_triples("[]", 20).is_some_and(|t| t.is_empty()));
        assert!(parse_triples(r#"[{"x":1}]"#, 20).is_none());
        assert!(
            parse_triples(r#"[{"subject":"a","object":"b","confidence":"high"}]"#, 20).is_none()
        );
    }

    #[test]
    fn prompts_window_the_text_and_list_concept_hints() {
        let long = "가".repeat(5000);
        assert_eq!(concept_prompt(&long, 12).matches('가').count(), TEXT_WINDOW);
        let concepts: Vec<String> = (0..20).map(|i| format!("c{i}")).collect();
        let prompt = triple_prompt("text", &concepts, 20);
        assert!(prompt.contains("Concepts already identified: c0, c1"));
        assert!(prompt.contains("c14") && !prompt.contains("c15"));
        assert!(enabled(None) && enabled(Some("YES")) && !enabled(Some("false")));
    }

    #[tokio::test]
    async fn the_two_pass_extraction_builds_a_reply() {
        let completer = Scripted {
            replies: Mutex::new(vec![
                r#"["Rust", "Lattice"]"#.into(),
                r#"[{"subject":"Rust","relation":"powers","object":"Lattice","evidence":"Rust powers Lattice.","confidence":0.9}]"#.into(),
            ]),
            prompts: Mutex::new(Vec::new()),
        };
        let text = "Rust powers Lattice. Lattice keeps a knowledge graph.";
        let reply = llm_extract(&completer, text, ExtractKind::Message)
            .await
            .expect("reply");
        assert_eq!(reply.concepts.len(), 2);
        assert_eq!(reply.triples.len(), 1);
        assert_eq!(completer.prompts.lock().expect("lock").len(), 2);
        let empty = Scripted {
            replies: Mutex::new(vec!["[]".into()]),
            prompts: Mutex::new(Vec::new()),
        };
        assert_eq!(
            llm_extract(&empty, text, ExtractKind::Document).await.err(),
            Some(LlmExtractError::Empty)
        );
    }
}
