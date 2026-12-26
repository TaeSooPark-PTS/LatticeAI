use std::collections::BTreeSet;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_search::bm25::{hybrid_bm25_vector_graph_search, GraphRagOptions, QueryVectorOverride};
use lattice_search::eval::rag_eval_dataset::{
    seed_versioned_dataset, UpdatedAtMode, VersionedRagDataset,
};
use lattice_search::service::Scope;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::client::ChatTurn;

pub enum Expected {
    Needle {
        key: String,
        tokens: u32,
    },
    Grounded {
        claims: Vec<String>,
        supporting: Vec<String>,
        retrieved: Vec<String>,
        abstain: bool,
    },
}

pub struct Case {
    pub id: String,
    pub messages: Vec<Value>,
    pub expected: Expected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityScore {
    pub case_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_sha256: Option<String>,
    pub reply: String,
    pub answer_correct: bool,
    pub complete: bool,
    pub context_in_range: Option<bool>,
    pub evidence_retrieved: Option<bool>,
    pub citations_correct: Option<bool>,
    pub passed: bool,
}

pub fn needle(tokens: u32, repetition: u32, seed: u64) -> Case {
    const WORDS: [&str; 16] = [
        " oak", " red", " bay", " snow", " sea", " town", " rain", " sun", " leaf", " rock",
        " sand", " hill", " ice", " wood", " land", " day",
    ];
    let depth = [10, 50, 90][(repetition % 3) as usize];
    let mut state = seed.wrapping_add(u64::from(repetition)).wrapping_add(1);
    let key = format!(
        "K{:08X}",
        (state.wrapping_mul(0x9e3779b97f4a7c15) >> 32) as u32
    );
    let words = tokens.saturating_sub(96);
    let mut record = String::with_capacity(words as usize * 5);
    for index in 0..words {
        if index == words * depth / 100 {
            record.push_str(&format!("\nThe archive access code is {key}.\n"));
        }
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        record.push_str(WORDS[(state >> 60) as usize]);
    }
    record.push_str("\nWhat is the archive access code? Reply with the code only.");
    Case {
        id: format!("needle-{tokens}-{depth}pct"),
        messages: vec![json!({"role": "user", "content": record})],
        expected: Expected::Needle { key, tokens },
    }
}

pub fn rag_cases() -> Result<Vec<Case>, String> {
    let dataset: VersionedRagDataset =
        serde_json::from_str(include_str!("../../../../datasets/rag_eval_v1.json"))
            .map_err(|e| e.to_string())?;
    let model = LocalEmbeddingModel::new(384);
    let conn = seed_versioned_dataset(&dataset, &model, UpdatedAtMode::ValidFrom)
        .map_err(|e| e.to_string())?;
    let mut categories = BTreeSet::new();
    let mut cases = Vec::new();
    for q in dataset
        .queries
        .iter()
        .filter(|q| categories.insert(q.category.as_str()))
    {
        let options = GraphRagOptions {
            limit: 8,
            scope: Scope::for_workspace(&q.workspace_id),
            include_historical: q.as_of.is_some(),
            query_embedding: Some(QueryVectorOverride {
                model_id: model.model_id().to_string(),
                vector: model.embed(&q.query),
                is_hash_fallback: true,
                fresh: Vec::new(),
            }),
            ..GraphRagOptions::default()
        };
        let result = hybrid_bm25_vector_graph_search(&conn, &model, &q.query, &options)
            .map_err(|e| e.to_string())?;
        let rows = result
            .get("matches")
            .or_else(|| result.get("results"))
            .and_then(Value::as_array)
            .ok_or("retriever returned no result array")?;
        let mut retrieved = Vec::new();
        let mut evidence = Vec::new();
        for row in rows {
            let id = row["id"].as_str().ok_or("retrieved row has no ID")?;
            let doc = dataset
                .documents
                .iter()
                .find(|d| d.doc_id == id)
                .ok_or_else(|| format!("unknown fixture document {id}"))?;
            if doc.workspace_id != q.workspace_id {
                return Err(format!(
                    "retrieval escaped the fixture workspace for {}",
                    q.id
                ));
            }
            evidence.push(json!({"id": id, "text": doc.text, "valid_from": doc.valid_from, "valid_to": doc.valid_to}));
            retrieved.push(doc.doc_id.clone());
        }
        let system = "Answer only from the supplied records. Return JSON with answer (a short string) and sources (the IDs supporting that answer). When the evidence is insufficient, return {\"answer\":\"UNKNOWN\",\"sources\":[]}.";
        cases.push(Case {
            id: q.id.clone(),
            messages: vec![json!({"role":"system","content":system}),
                json!({"role":"user","content":json!({"records": evidence,"as_of":q.as_of,"question":q.query}).to_string()})],
            expected: Expected::Grounded {
                claims: q.expected_key_claims.clone(), supporting: q.supporting_span_doc_ids.clone(),
                retrieved, abstain: q.expect_abstain,
            },
        });
    }
    Ok(cases)
}

#[derive(Deserialize)]
struct Answer {
    answer: String,
    sources: Vec<String>,
}

fn includes_claim(answer: &str, claim: &str) -> bool {
    let answer = answer.to_lowercase();
    let claim = claim.to_lowercase();
    answer.match_indices(&claim).any(|(offset, _)| {
        let next = offset + claim.len();
        !answer[..offset]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
            && !answer[next..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric)
    })
}

impl Case {
    pub fn score(&self, turn: &ChatTurn) -> QualityScore {
        self.score_reply(
            &turn.text,
            turn.sample.prompt_tokens,
            turn.sample.finish.as_deref(),
        )
    }

    pub(super) fn score_reply(
        &self,
        reply: &str,
        prompt_tokens: u64,
        finish: Option<&str>,
    ) -> QualityScore {
        let complete = finish == Some("stop");
        let (answer_correct, context_in_range, evidence_retrieved, citations_correct) = match &self
            .expected
        {
            Expected::Needle { key, tokens } => {
                let measured = prompt_tokens.saturating_mul(100);
                let target = u64::from(*tokens);
                (
                    reply.trim() == key,
                    Some((target * 95..=target * 105).contains(&measured)),
                    None,
                    None,
                )
            }
            Expected::Grounded {
                claims,
                supporting,
                retrieved,
                abstain,
            } => {
                let answer = serde_json::from_str::<Answer>(reply).ok();
                let grounded = supporting.iter().all(|id| retrieved.contains(id));
                let correct = answer.as_ref().is_some_and(|a| {
                    if *abstain {
                        a.answer.trim() == "UNKNOWN"
                    } else {
                        !claims.is_empty() && claims.iter().all(|c| includes_claim(&a.answer, c))
                    }
                });
                let cited = answer.is_some_and(|a| {
                    if *abstain {
                        a.sources.is_empty()
                    } else {
                        !a.sources.is_empty()
                            && a.sources
                                .iter()
                                .all(|id| supporting.contains(id) && retrieved.contains(id))
                            && supporting.iter().all(|id| a.sources.contains(id))
                    }
                });
                (correct, None, Some(grounded), Some(cited))
            }
        };
        let mut digest = Sha256::new();
        for message in &self.messages {
            let bytes = message.to_string();
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes.as_bytes());
        }
        QualityScore {
            prompt_sha256: Some(lattice_backends::assets::hex(&digest.finalize())),
            case_id: self.id.clone(),
            reply: reply.to_owned(),
            answer_correct,
            complete,
            context_in_range,
            evidence_retrieved,
            citations_correct,
            passed: complete
                && answer_correct
                && context_in_range != Some(false)
                && citations_correct != Some(false)
                && evidence_retrieved != Some(false),
        }
    }
}
