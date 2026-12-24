use std::collections::{BTreeSet, HashMap};

use lattice_base::embeddings::LocalEmbeddingModel;
use serde::Serialize;
use serde_json::{json, Value};

use super::{CommunityResult, CommunitySummary};
use crate::grounding::{
    build_abstention_messages, content_tokens, verify_grounding_and_abstention, AbstentionReason,
    EvidencePassage,
};

pub const DEFAULT_MAX_COMMUNITIES: usize = 6;
pub const MAX_COMMUNITIES_CAP: usize = 32;
const PARTIAL_SENTENCES: usize = 2;
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
const LEXICAL_SHARE: f64 = 0.7;
const MIN_CENTROID_SIMILARITY: f64 = 0.2;

#[derive(Debug, Clone, PartialEq)]
pub struct GlobalSearchRequest {
    pub query: String,
    pub level: usize,
    pub max_communities: usize,
}

impl GlobalSearchRequest {
    pub fn from_body(body: &Value) -> Result<Self, String> {
        let query = body
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if query.is_empty() {
            return Err("query is required".into());
        }
        let level = body
            .get("level")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(2) as usize;
        let max_communities = body
            .get("max_communities")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_MAX_COMMUNITIES, |v| v as usize)
            .clamp(1, MAX_COMMUNITIES_CAP);
        Ok(Self {
            query,
            level,
            max_communities,
        })
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CommunityPartial {
    pub community_id: String,
    pub title: String,
    pub level: usize,
    pub score: f64,
    pub lexical_score: f64,
    pub centroid_similarity: f64,
    pub partial_answer: String,
    pub citations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GroundedCitation {
    pub node_id: String,
    pub title: String,
    pub community_id: String,
    pub snippet: String,
}

struct CommunityDoc<'a> {
    summary: &'a CommunitySummary,
    tokens: Vec<String>,
    text: String,
}

fn community_text(
    result: &CommunityResult,
    summary: &CommunitySummary,
    members: &HashMap<&str, usize>,
) -> String {
    let mut text = format!(
        "{} {} {}",
        summary.title,
        summary.summary,
        summary.top_terms.join(" ")
    );
    for id in summary.member_ids.iter().take(64) {
        if let Some(&index) = members.get(id.as_str()) {
            let node = &result.input.nodes[index];
            text.push(' ');
            text.push_str(&node.title);
            text.push(' ');
            text.push_str(&node.summary.chars().take(400).collect::<String>());
        }
    }
    text
}

fn bm25(query: &[String], docs: &[CommunityDoc<'_>]) -> Vec<f64> {
    let count = docs.len() as f64;
    let average = docs.iter().map(|d| d.tokens.len()).sum::<usize>() as f64 / count.max(1.0);
    let terms: BTreeSet<&String> = query.iter().collect();
    docs.iter()
        .map(|doc| {
            let length = doc.tokens.len() as f64;
            terms
                .iter()
                .map(|term| {
                    let frequency = doc.tokens.iter().filter(|t| t == term).count() as f64;
                    if frequency == 0.0 {
                        return 0.0;
                    }
                    let containing = docs.iter().filter(|d| d.tokens.contains(term)).count() as f64;
                    let idf = ((count - containing + 0.5) / (containing + 0.5) + 1.0).ln();
                    let norm = BM25_K1 * (1.0 - BM25_B + BM25_B * length / average.max(1.0));
                    idf * frequency * (BM25_K1 + 1.0) / (frequency + norm)
                })
                .sum()
        })
        .collect()
}

fn sentences(text: &str) -> Vec<String> {
    text.split(['.', '!', '?', '。', '\n'])
        .map(str::trim)
        .filter(|s| s.chars().count() >= 8)
        .map(str::to_string)
        .collect()
}

fn overlap(tokens: &[String], query: &BTreeSet<String>) -> usize {
    tokens.iter().filter(|t| query.contains(*t)).count()
}

fn map_partial(
    result: &CommunityResult,
    summary: &CommunitySummary,
    members: &HashMap<&str, usize>,
    query: &BTreeSet<String>,
) -> (String, Vec<GroundedCitation>) {
    let mut scored: Vec<(usize, String, usize)> = Vec::new();
    for id in &summary.member_ids {
        let Some(&index) = members.get(id.as_str()) else {
            continue;
        };
        let node = &result.input.nodes[index];
        for sentence in sentences(&format!("{}. {}", node.title, node.summary)) {
            let hits = overlap(&content_tokens(&sentence), query);
            if hits > 0 {
                scored.push((hits, sentence, index));
            }
        }
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.1.cmp(&b.1))
    });
    let floor = scored.first().map_or(1, |best| best.0.div_ceil(2));
    scored.retain(|candidate| candidate.0 >= floor);
    let mut seen = BTreeSet::new();
    let mut picked = Vec::new();
    let mut citations = Vec::new();
    for (_, sentence, index) in scored {
        if picked.len() == PARTIAL_SENTENCES || !seen.insert(sentence.clone()) {
            continue;
        }
        let node = &result.input.nodes[index];
        if !citations
            .iter()
            .any(|c: &GroundedCitation| c.node_id == node.id)
        {
            citations.push(GroundedCitation {
                node_id: node.id.clone(),
                title: node.title.clone(),
                community_id: summary.community_id.clone(),
                snippet: sentence.chars().take(240).collect(),
            });
        }
        picked.push(sentence);
    }
    (picked.join(". "), citations)
}

fn abstain(
    result: &CommunityResult,
    request: &GlobalSearchRequest,
    reason: AbstentionReason,
    fallbacks: Vec<String>,
) -> Value {
    let (en, ko) = build_abstention_messages(reason);
    json!({
        "query": request.query,
        "level": request.level,
        "answer": en,
        "answer_ko": ko,
        "abstained": true,
        "community_partials": [],
        "citations": [],
        "grounding": {
            "should_abstain": true,
            "abstention_reason": reason,
            "claim_support_ratio": 0.0,
            "query_alignment_score": 0.0,
            "citation_precision": 0.0,
            "citation_recall": 0.0,
        },
        "fallbacks": fallbacks,
        "communities_considered": result.at_level(request.level).count(),
        "synthesis": "deterministic",
    })
}

pub fn global_search(result: &CommunityResult, request: &GlobalSearchRequest) -> Value {
    let mut fallbacks = vec!["deterministic_synthesis".to_string()];
    let candidates: Vec<&CommunitySummary> = result.at_level(request.level).collect();
    if result.input.nodes.is_empty() || candidates.is_empty() {
        fallbacks.push("empty_corpus".into());
        return abstain(
            result,
            request,
            AbstentionReason::NoRetrievedEvidence,
            fallbacks,
        );
    }
    let members: HashMap<&str, usize> = result
        .input
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let docs: Vec<CommunityDoc<'_>> = candidates
        .iter()
        .map(|summary| {
            let text = community_text(result, summary, &members);
            CommunityDoc {
                summary,
                tokens: content_tokens(&text),
                text,
            }
        })
        .collect();
    let query_tokens = content_tokens(&request.query);
    let lexical = bm25(&query_tokens, &docs);
    let top_lexical = lexical.iter().copied().fold(0.0, f64::max);
    let model = LocalEmbeddingModel::default();
    let query_vector = model.embed(&request.query);
    let mut ranked: Vec<(f64, f64, f64, &CommunityDoc<'_>)> = docs
        .iter()
        .zip(&lexical)
        .map(|(doc, lex)| {
            let similarity = model
                .similarity(&query_vector, &model.embed(&doc.text))
                .unwrap_or(0.0);
            let lex_norm = if top_lexical > 0.0 {
                lex / top_lexical
            } else {
                0.0
            };
            let score = LEXICAL_SHARE * lex_norm + (1.0 - LEXICAL_SHARE) * similarity.max(0.0);
            (score, *lex, similarity, doc)
        })
        .filter(|(_, lex, similarity, _)| *lex > 0.0 || *similarity >= MIN_CENTROID_SIMILARITY)
        .collect();
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.3.summary.community_id.cmp(&b.3.summary.community_id))
    });
    ranked.truncate(request.max_communities);
    let query_set: BTreeSet<String> = query_tokens.iter().cloned().collect();
    let mut partials = Vec::new();
    let mut citations: Vec<GroundedCitation> = Vec::new();
    for (score, lex, similarity, doc) in &ranked {
        let (partial, cited) = map_partial(result, doc.summary, &members, &query_set);
        if partial.is_empty() {
            continue;
        }
        for citation in &cited {
            if !citations.iter().any(|c| c.node_id == citation.node_id) {
                citations.push(citation.clone());
            }
        }
        partials.push(CommunityPartial {
            community_id: doc.summary.community_id.clone(),
            title: doc.summary.title.clone(),
            level: doc.summary.level,
            score: (score * 1e4).round() / 1e4,
            lexical_score: (lex * 1e4).round() / 1e4,
            centroid_similarity: (similarity * 1e4).round() / 1e4,
            partial_answer: partial,
            citations: cited.into_iter().map(|c| c.node_id).collect(),
        });
    }
    if partials.is_empty() {
        fallbacks.push("no_community_matched".into());
        return abstain(
            result,
            request,
            AbstentionReason::InsufficientQueryAlignment,
            fallbacks,
        );
    }
    let answer = partials
        .iter()
        .map(|p| format!("- {}: {}.", p.title, p.partial_answer))
        .collect::<Vec<_>>()
        .join("\n");
    let passages: Vec<EvidencePassage> = citations
        .iter()
        .filter_map(|c| {
            members
                .get(c.node_id.as_str())
                .map(|i| (c, &result.input.nodes[*i]))
        })
        .map(|(c, node)| EvidencePassage {
            id: c.node_id.clone(),
            title: node.title.clone(),
            text: node.summary.clone(),
            is_superseded: false,
            confidence: 1.0,
        })
        .collect();
    let claims = partials
        .iter()
        .map(|p| p.partial_answer.clone())
        .collect::<Vec<_>>()
        .join(". ");
    let cited: Vec<String> = citations.iter().map(|c| c.node_id.clone()).collect();
    let verdict = verify_grounding_and_abstention(&request.query, &passages, Some(&claims), &cited);
    if verdict.should_abstain {
        let reason = verdict
            .abstention_reason
            .unwrap_or(AbstentionReason::UnsupportedAnswerClaims);
        fallbacks.push(format!(
            "grounding_{}",
            serde_json::to_value(reason)
                .unwrap_or(Value::Null)
                .as_str()
                .unwrap_or("abstained")
        ));
        return abstain(result, request, reason, fallbacks);
    }
    json!({
        "query": request.query,
        "level": request.level,
        "answer": answer,
        "abstained": false,
        "community_partials": partials,
        "citations": citations,
        "grounding": {
            "should_abstain": false,
            "abstention_reason": Value::Null,
            "claim_support_ratio": verdict.claim_support_ratio,
            "query_alignment_score": verdict.query_alignment_score,
            "citation_precision": verdict.citation_precision,
            "citation_recall": verdict.citation_recall,
        },
        "fallbacks": fallbacks,
        "communities_considered": candidates.len(),
        "synthesis": "deterministic",
    })
}
