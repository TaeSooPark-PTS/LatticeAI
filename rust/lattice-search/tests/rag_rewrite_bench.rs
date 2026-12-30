#![cfg(feature = "eval")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_search::context::{finalize_knowledge, knowledge_fetch_limit, knowledge_search_ranked};
use lattice_search::context_parents::parents_for_payload;
use lattice_search::eval::rag_eval_dataset::{
    load_versioned_dataset, seed_versioned_dataset_with, UpdatedAtMode,
};
use lattice_search::mmr::{diversify, DiversityConfig};
use lattice_search::query_plan::{
    build_rewrite_prompt, parse_rewrite_candidates, plan_query, QueryPlan,
};
use lattice_search::self_rag::{assess, is_evidence, requires_grounding};
use lattice_search::temporal::{search_text_for, TemporalRanking};
use lattice_search::ContextRequest;
use serde_json::{json, Value};

const EVAL_NOW_SECS: f64 = 1_780_000_000.0;
const REWRITE_TIMEOUT: Duration = Duration::from_millis(2_500);

fn hit_ids(payload: &Value) -> Vec<String> {
    payload
        .get("matches")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    row.pointer("/metadata/source_node")
                        .or_else(|| row.pointer("/metadata/parent_node_id"))
                        .or_else(|| row.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn recall_at_k(hits: &[String], expected: &[String], k: usize) -> f64 {
    if expected.is_empty() {
        return 1.0;
    }
    let top: Vec<&String> = hits.iter().take(k).collect();
    let found = expected.iter().filter(|doc| top.contains(doc)).count();
    found as f64 / expected.len() as f64
}

fn p95(samples: &mut [f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((samples.len() as f64 * 0.95).ceil() as usize).saturating_sub(1);
    samples[idx.min(samples.len() - 1)]
}

fn run_search(
    conn: &rusqlite::Connection,
    embedder: &LocalEmbeddingModel,
    request: &ContextRequest,
    evidence_only: bool,
) -> Value {
    let Ok((mut payload, plan)) = knowledge_search_ranked(conn, embedder, request) else {
        return json!({"matches": []});
    };
    if evidence_only {
        if let Some(matches) = payload.get_mut("matches").and_then(Value::as_array_mut) {
            matches.retain(is_evidence);
        }
    }
    if let Some(mut plan) = plan {
        let pool = knowledge_fetch_limit(request);
        finalize_knowledge(&mut plan, &mut payload, request, pool);
    }
    if let Some(matches) = payload.get_mut("matches").and_then(Value::as_array_mut) {
        let (selected, _) = diversify(
            std::mem::take(matches),
            request.knowledge_limit.clamp(1, 32) as usize,
            &DiversityConfig::from_lookup(|_| None),
        );
        *matches = selected;
    }
    payload
}

async fn ollama_rewrite(
    client: &lattice_egress::Client,
    endpoint: &str,
    model: &str,
    plan: &QueryPlan,
    reason: Option<&str>,
) -> (Vec<String>, u64) {
    let prompt = build_rewrite_prompt(plan, reason);
    let body = json!({
        "model": model,
        "stream": false,
        "options": {"temperature": 0.1, "num_predict": 96},
        "messages": [
            {"role": "system", "content": "Output only a JSON array of 2 to 3 short search queries."},
            {"role": "user", "content": prompt}
        ]
    });
    let started = Instant::now();
    let res = tokio::time::timeout(
        REWRITE_TIMEOUT,
        client
            .post(format!("{endpoint}/api/chat"))
            .json(&body)
            .send(),
    )
    .await;
    let ms = started.elapsed().as_millis() as u64;
    let Ok(Ok(resp)) = res else {
        return (Vec::new(), ms);
    };
    let Ok(parsed) = resp.json::<Value>().await else {
        return (Vec::new(), ms);
    };
    let text = parsed
        .pointer("/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    (parse_rewrite_candidates(text, plan), ms)
}

async fn bench_dataset(name: &str, endpoint: &str, model: &str, rewrite_on: bool) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dataset = load_versioned_dataset(&root.join("datasets").join(name)).expect("dataset");
    let embedder = LocalEmbeddingModel::new(384);
    let conn = seed_versioned_dataset_with(&dataset, &embedder, UpdatedAtMode::ValidFrom, None)
        .expect("seed");
    let client = HttpClientSpec::new(HttpPurpose::LocalService)
        .bypass_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("client");
    let ranking = TemporalRanking::from_env();

    let mut recall_sum = 0.0f64;
    let mut recall_count = 0usize;
    let mut latencies_ms = Vec::new();
    let mut rewrite_latencies_ms = Vec::new();
    let mut triggered = 0usize;
    let mut adopted = 0usize;
    let mut recall_improved = 0usize;

    for q in &dataset.queries {
        let started = Instant::now();
        let plan = plan_query(&q.query, &[]);
        let search_text = search_text_for(&plan.standalone, EVAL_NOW_SECS, &ranking);
        let request = ContextRequest {
            query: search_text,
            sub_queries: plan.sub_queries.clone(),
            annotate_temporal: true,
            density_aware: true,
            knowledge: true,
            knowledge_limit: 8,
            workspace_id: Some(q.workspace_id.clone()),
            now_secs: EVAL_NOW_SECS,
            temporal: Some(ranking.clone()),
            as_of: q.as_of.clone(),
            ..ContextRequest::default()
        };
        let force_gate =
            requires_grounding(&plan.original) || !q.supporting_span_doc_ids.is_empty();
        let mut payload = run_search(&conn, &embedder, &request, force_gate);
        let parents = parents_for_payload(&conn, &payload, 8);
        let matches = payload
            .get("matches")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut verdict = assess(&plan.standalone, matches, &parents, false, false);

        if !verdict.sufficient {
            let expanded = ContextRequest {
                sub_queries: plan.expanded_queries(),
                ..request.clone()
            };
            let retried = run_search(&conn, &embedder, &expanded, force_gate);
            let r_parents = parents_for_payload(&conn, &retried, 8);
            let r_matches = retried
                .get("matches")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let candidate = assess(&plan.standalone, r_matches, &r_parents, false, false);
            if candidate.improves_on(&verdict) {
                payload = retried;
                verdict = candidate;
            }
        }

        let before_hits = hit_ids(&payload);
        let before_recall = if !q.expect_abstain && !q.supporting_span_doc_ids.is_empty() {
            Some(recall_at_k(&before_hits, &q.supporting_span_doc_ids, 5))
        } else {
            None
        };

        if rewrite_on && !verdict.sufficient {
            triggered += 1;
            let reason = verdict
                .reason
                .map(lattice_search::grounding::abstention_reason_slug);
            let (rewrites, rw_ms) = ollama_rewrite(&client, endpoint, model, &plan, reason).await;
            rewrite_latencies_ms.push(rw_ms as f64);
            if !rewrites.is_empty() {
                let rw_req = ContextRequest {
                    sub_queries: rewrites,
                    ..request.clone()
                };
                let retried = run_search(&conn, &embedder, &rw_req, force_gate);
                let r_parents = parents_for_payload(&conn, &retried, 8);
                let r_matches = retried
                    .get("matches")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let candidate = assess(&plan.standalone, r_matches, &r_parents, false, false);
                if candidate.improves_on(&verdict) {
                    adopted += 1;
                    payload = retried;
                    let after_hits = hit_ids(&payload);
                    if let Some(before) = before_recall {
                        let after = recall_at_k(&after_hits, &q.supporting_span_doc_ids, 5);
                        if after > before {
                            recall_improved += 1;
                        }
                    }
                }
            }
        }

        latencies_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        if !q.expect_abstain && !q.supporting_span_doc_ids.is_empty() {
            let hits = hit_ids(&payload);
            recall_sum += recall_at_k(&hits, &q.supporting_span_doc_ids, 5);
            recall_count += 1;
        }
    }

    let mean_recall = if recall_count > 0 {
        recall_sum / recall_count as f64
    } else {
        0.0
    };
    let p95_ms = p95(&mut latencies_ms);
    let rw_p95_ms = p95(&mut rewrite_latencies_ms);
    let hit_rate = if triggered > 0 {
        adopted as f64 / triggered as f64 * 100.0
    } else {
        0.0
    };
    let summary: BTreeMap<&str, Value> = BTreeMap::from([
        ("dataset", json!(name)),
        ("rewrite_on", json!(rewrite_on)),
        ("queries", json!(dataset.queries.len())),
        ("scored_queries", json!(recall_count)),
        (
            "recall_at_5",
            json!((mean_recall * 10_000.0).round() / 10_000.0),
        ),
        ("p95_ms", json!((p95_ms * 100.0).round() / 100.0)),
        ("triggered", json!(triggered)),
        ("adopted", json!(adopted)),
        ("recall_improved", json!(recall_improved)),
        ("hit_rate_pct", json!((hit_rate * 100.0).round() / 100.0)),
        ("rewrite_p95_ms", json!((rw_p95_ms * 100.0).round() / 100.0)),
    ]);
    println!("BENCH_JSON: {}", serde_json::to_string(&summary).unwrap());
}

#[tokio::test]
#[ignore]
async fn rag_query_rewrite_benchmark() {
    let endpoint = std::env::var("LATTICEAI_BENCH_OLLAMA_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string());
    let model =
        std::env::var("LATTICEAI_BENCH_OLLAMA_MODEL").unwrap_or_else(|_| "qwen2.5:3b".to_string());
    for dataset in ["rag_eval_v1.json", "rag_eval_ko_v1.json"] {
        bench_dataset(dataset, &endpoint, &model, false).await;
        bench_dataset(dataset, &endpoint, &model, true).await;
    }
}
