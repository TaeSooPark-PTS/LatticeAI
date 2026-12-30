use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_search::history::{history as read_history, HistoryScope};
use lattice_search::mmr::{diversify, DiversityConfig};
use lattice_search::query_embed::{
    resolve_query_embedding_in, QueryEmbedResolution, SemanticIndex,
};
use lattice_search::query_plan::{
    build_rewrite_prompt, parse_rewrite_candidates, query_rewrite_enabled, QueryPlan, RewriteMeta,
};
use lattice_search::self_rag::{assess, is_evidence, owner_of, Sufficiency};
use lattice_search::service::Scope;
use lattice_search::{ContextRequest, LeaveOut};
use lattice_store_api::answers::ChatText;
use serde_json::{json, Value};

use crate::boundary::strip_cloud_prefix;
use crate::pyvalue::field;
use crate::state::ChatState;

const HISTORY_MESSAGES: usize = 6;
const HISTORY_MESSAGE_CHARS: usize = 500;
const REWRITE_TIMEOUT: Duration = Duration::from_millis(2_500);
pub(crate) const IMAGE_MARKER: &str = "\n[Image attached]";

/// The query vector of a turn, with the newest chunks the caller may read that have none yet.
pub(crate) async fn embed_query(
    state: &ChatState,
    query: &str,
    allowed: Option<&BTreeSet<String>>,
) -> QueryEmbedResolution {
    let scope = Scope {
        allowed_workspaces: allowed.cloned(),
        include_legacy_global: false,
    };
    let index = state
        .read_conn()
        .map(|conn| SemanticIndex::read(&conn, &scope))
        .unwrap_or_default();
    resolve_query_embedding_in(index, &state.text_models, query).await
}

pub(crate) fn prior_user_messages(
    state: &ChatState,
    user_email: Option<&str>,
    conversation_id: Option<&str>,
    workspace_id: Option<&str>,
) -> Vec<String> {
    let Some(conversation_id) = conversation_id.filter(|id| !id.is_empty()) else {
        return Vec::new();
    };
    let Some(conn) = state.read_conn() else {
        return Vec::new();
    };
    let scope = HistoryScope {
        user_email: user_email
            .filter(|email| !email.is_empty())
            .map(str::to_string),
        allowed_workspaces: workspace_id
            .filter(|id| !id.is_empty())
            .map(|id| vec![id.to_string()]),
        include_legacy_global: false,
    };
    let rows = read_history(&conn, Some(conversation_id), None, &scope).unwrap_or_default();
    let mut recent: Vec<String> = rows
        .iter()
        .rev()
        .filter(|row| field(row, "role") == "user")
        .map(|row| spoken_text(&field(row, "content")))
        .filter(|content| !content.trim().is_empty())
        .take(HISTORY_MESSAGES)
        .collect();
    recent.reverse();
    recent
}

fn spoken_text(content: &str) -> String {
    let content = content.strip_suffix(IMAGE_MARKER).unwrap_or(content);
    strip_cloud_prefix(content)
        .chars()
        .take(HISTORY_MESSAGE_CHARS)
        .collect()
}

pub(crate) struct Retrieved {
    pub payload: Value,
    pub historical: bool,
    pub diversity: Value,
}

impl Retrieved {
    pub fn matches(&self) -> &[Value] {
        self.payload
            .get("matches")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

/// Leaves the records of earlier times that this same question was asked and answered out of a
/// search.
pub(crate) fn without_echoes(
    state: &ChatState,
    reader: Option<&str>,
    workspace: Option<&str>,
    question: &str,
) -> Option<LeaveOut> {
    let echoes = state.answers.as_ref()?.echoes(reader, workspace, question);
    Some(LeaveOut::new(move |item| {
        chat_text(item).is_some_and(|text| echoes(&text))
    }))
}

fn chat_text(item: &Value) -> Option<ChatText<'_>> {
    let by_person = match owner_of(item).split_once(':')?.0 {
        "message" => true,
        "airesponse" | "conversation" => false,
        _ => return None,
    };
    Some(ChatText {
        text: item.get("summary").and_then(Value::as_str)?,
        by_person,
    })
}

pub(crate) async fn retrieve(
    state: &ChatState,
    request: &ContextRequest,
    evidence_only: bool,
    export: Option<&crate::boundary::HybridPolicy>,
) -> Option<Retrieved> {
    let (mut payload, plan) = state.read_conn().and_then(|conn| {
        lattice_search::context::knowledge_search_ranked(
            &conn,
            &LocalEmbeddingModel::default(),
            request,
        )
        .ok()
    })?;
    if evidence_only {
        if let Some(matches) = payload.get_mut("matches").and_then(Value::as_array_mut) {
            matches.retain(is_evidence);
        }
    }
    let rerank_query = plan
        .as_ref()
        .map(|plan| plan.search_query().to_string())
        .unwrap_or_else(|| request.query.clone());
    lattice_search::rerank::rerank_report(
        &state.text_models,
        &rerank_query,
        &mut payload,
        &lattice_search::rerank::RerankConfig::from_env(),
    )
    .await;
    let mut historical = false;
    if let Some(mut plan) = plan {
        historical = plan.include_historical();
        let pool = lattice_search::context::knowledge_fetch_limit(request);
        lattice_search::context::finalize_knowledge(&mut plan, &mut payload, request, pool);
    }
    let mut diversity = Value::Null;
    if let Some(matches) = payload.get_mut("matches").and_then(Value::as_array_mut) {
        if let Some(policy) = export {
            let conn = state.read_conn()?;
            *matches =
                crate::cloud::exportable_matches(&conn, std::mem::take(matches), Some(policy));
            for item in matches.iter_mut() {
                if let Some(meta) = item.get_mut("metadata").and_then(Value::as_object_mut) {
                    meta.remove(lattice_graph_store::graph_write::chunk_parents::PARENT_ID_FIELD);
                }
                if let Some(node) = item.as_object_mut() {
                    node.remove("graph_context");
                }
            }
        }
        let (selected, report) = diversify(
            std::mem::take(matches),
            request.knowledge_limit.clamp(1, 32) as usize,
            &DiversityConfig::from_env(),
        );
        *matches = selected;
        diversity = report;
    }
    Some(Retrieved {
        payload,
        historical,
        diversity,
    })
}

fn sufficiency(
    state: &ChatState,
    plan: &QueryPlan,
    request: &ContextRequest,
    found: &Retrieved,
) -> Sufficiency {
    let parents = state
        .read_conn()
        .map(|conn| {
            lattice_search::context_parents::parents_for_payload(
                &conn,
                &found.payload,
                found.matches().len() as i64,
            )
        })
        .unwrap_or_default();
    let semantic = request
        .query_embedding
        .as_ref()
        .is_some_and(|embedding| !embedding.is_hash_fallback);
    assess(
        &plan.standalone,
        found.matches(),
        &parents,
        found.historical,
        semantic,
    )
}

pub(crate) struct Gated {
    pub found: Option<Retrieved>,
    pub abstention: Option<Sufficiency>,
    pub report: Value,
    pub expanded: Option<Vec<String>>,
}

impl Gated {
    pub fn plan_for(&self, plan: &QueryPlan) -> QueryPlan {
        QueryPlan {
            sub_queries: self
                .expanded
                .clone()
                .unwrap_or_else(|| plan.sub_queries.clone()),
            ..plan.clone()
        }
    }
}

pub(super) fn unavailable(plan: &QueryPlan) -> Sufficiency {
    assess(&plan.standalone, &[], &BTreeMap::new(), false, false)
}

/// `request` with what is no evidence left out before anything is ranked, so that chats about a
/// record neither push it down nor change which records are found.
fn evidence_only(request: &ContextRequest) -> ContextRequest {
    let echoes = request.leave_out.clone();
    ContextRequest {
        leave_out: Some(LeaveOut::new(move |item| {
            !is_evidence(item) || echoes.as_ref().is_some_and(|echoes| echoes.picks(item))
        })),
        ..request.clone()
    }
}

pub(crate) async fn rewrite_queries(
    state: &ChatState,
    local_model_id: Option<&str>,
    plan: &QueryPlan,
    verdict: &Sufficiency,
    email: Option<&str>,
    workspace: Option<&str>,
) -> RewriteMeta {
    if !query_rewrite_enabled() {
        return RewriteMeta::skipped("disabled");
    }
    let Some(model_id) = local_model_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return RewriteMeta::skipped("no_warm_local_model");
    };
    if state.model_profile(model_id).off_device {
        return RewriteMeta::skipped("cloud_model_disallowed");
    }
    let Some(worker) = state.worker_for(email, workspace) else {
        return RewriteMeta::skipped("no_warm_local_model");
    };
    let reason = verdict
        .reason
        .map(lattice_search::grounding::abstention_reason_slug);
    let prompt = build_rewrite_prompt(plan, reason);
    let started = Instant::now();
    let completion = tokio::time::timeout(
        REWRITE_TIMEOUT,
        super::model::collect_completion(
            Some(&worker),
            Some(model_id),
            &prompt,
            "You rewrite search queries for local retrieval. Output only a JSON string array.",
            128,
            0.1,
            None,
            false,
            crate::worker::ChatLayout::Legacy,
        ),
    )
    .await;
    let latency_ms = started.elapsed().as_millis() as u64;
    let Ok(done) = completion else {
        return RewriteMeta {
            attempted: true,
            adopted: false,
            queries: Vec::new(),
            latency_ms,
            reason: "timeout".to_string(),
        };
    };
    if done.error.is_some() || done.text.trim().is_empty() {
        return RewriteMeta {
            attempted: true,
            adopted: false,
            queries: Vec::new(),
            latency_ms,
            reason: "local_model_unavailable".to_string(),
        };
    }
    let queries = parse_rewrite_candidates(&done.text, plan);
    if queries.is_empty() {
        return RewriteMeta {
            attempted: true,
            adopted: false,
            queries,
            latency_ms,
            reason: "no_valid_candidates".to_string(),
        };
    }
    RewriteMeta {
        attempted: true,
        adopted: false,
        queries,
        latency_ms,
        reason: "ok".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn retrieve_gated(
    state: &ChatState,
    plan: &QueryPlan,
    request: &ContextRequest,
    required: bool,
    export: Option<&crate::boundary::HybridPolicy>,
    local_model_id: Option<&str>,
    email: Option<&str>,
    workspace: Option<&str>,
) -> Gated {
    let evidence = required.then(|| evidence_only(request));
    let request = evidence.as_ref().unwrap_or(request);
    let ungated = |found| Gated {
        found,
        abstention: None,
        report: json!({"required": required, "attempts":1,"retried": false}),
        expanded: None,
    };
    let first = retrieve(state, request, required, export).await;
    if !required {
        return ungated(first);
    }
    let Some(found) = first else {
        let verdict = unavailable(plan);
        return Gated {
            found: None,
            report: json!({"required": true, "attempts":1,"retried": false, "verdict": verdict.as_json()}),
            abstention: Some(verdict),
            expanded: None,
        };
    };
    let verdict = sufficiency(state, plan, request, &found);
    if verdict.sufficient {
        return Gated {
            report: json!({"required": true, "attempts":1,"retried": false, "verdict": verdict.as_json()}),
            found: Some(found),
            abstention: None,
            expanded: None,
        };
    }
    let expanded = ContextRequest {
        sub_queries: plan.expanded_queries(),
        ..request.clone()
    };
    let first = verdict.as_json();
    let mut selected = "first";
    let (mut found, mut verdict) = match retrieve(state, &expanded, true, export).await {
        Some(retried) => {
            let candidate = sufficiency(state, plan, &expanded, &retried);
            if candidate.improves_on(&verdict) {
                selected = "expanded";
                (retried, candidate)
            } else {
                (found, verdict)
            }
        }
        None => (found, verdict),
    };
    let mut attempts = 2usize;
    let mut chosen_queries = expanded.sub_queries;
    let mut rewrite_meta = RewriteMeta::skipped("sufficient_after_expand");
    if !verdict.sufficient {
        rewrite_meta =
            rewrite_queries(state, local_model_id, plan, &verdict, email, workspace).await;
        if !rewrite_meta.queries.is_empty() {
            attempts = 3;
            let rewritten = ContextRequest {
                sub_queries: rewrite_meta.queries.clone(),
                ..request.clone()
            };
            if let Some(retried) = retrieve(state, &rewritten, true, export).await {
                let candidate = sufficiency(state, plan, &rewritten, &retried);
                if candidate.improves_on(&verdict) {
                    selected = "rewrite";
                    rewrite_meta.adopted = true;
                    chosen_queries = rewrite_meta.queries.clone();
                    found = retried;
                    verdict = candidate;
                } else {
                    rewrite_meta.reason = "not_improved".to_string();
                }
            } else {
                rewrite_meta.reason = "retrieval_empty".to_string();
            }
        }
    }
    Gated {
        report: json!({
            "required": true,
            "attempts": attempts,
            "retried": true,
            "first": first,
            "selected": selected,
            "verdict": verdict.as_json(),
            "rewrite": rewrite_meta.as_json(),
        }),
        abstention: (!verdict.sufficient).then(|| verdict.clone()),
        found: Some(found),
        expanded: Some(chosen_queries),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_turns_lose_routing_and_attachment_markers() {
        assert_eq!(
            spoken_text("/cloud Phoenix plan\n[Image attached]"),
            "Phoenix plan"
        );
        assert_eq!(spoken_text("Phoenix plan"), "Phoenix plan");
    }

    #[test]
    fn a_retried_gate_hands_its_expanded_queries_to_the_provider_lane() {
        let plan = lattice_search::query_plan::plan_query("compare Postgres and SQLite", &[]);
        let mut gated = Gated {
            found: None,
            abstention: None,
            report: Value::Null,
            expanded: None,
        };
        assert_eq!(gated.plan_for(&plan), plan);
        gated.expanded = Some(plan.expanded_queries());
        assert_eq!(gated.plan_for(&plan).sub_queries, plan.expanded_queries());
    }
}
