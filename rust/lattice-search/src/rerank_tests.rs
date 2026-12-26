use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lattice_egress::text_models::FnReranker;

fn item(id: &str, title: &str, summary: &str, score: f64) -> Value {
    json!({"id": id, "title": title, "summary": summary, "score": score})
}

fn sample(count: usize) -> Vec<Value> {
    (0..count)
        .map(|index| {
            item(
                &format!("n{index}"),
                &format!("Title {index}"),
                &format!("Body {index}"),
                1.0 - index as f64 * 0.01,
            )
        })
        .collect()
}

fn ids(matches: &[Value]) -> Vec<String> {
    matches.iter().map(match_id).collect()
}

fn spawn(mode: &'static str, delay: Duration) -> (TextModels, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let reranker = FnReranker::new(
        "cross-encoder:BAAI/bge-reranker-v2-m3",
        Arc::new(move |_query, documents: Vec<String>| {
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                match mode {
                    "unavailable" => Err(TextModelError::failed("reranker unavailable", true)),
                    "short" => Ok(vec![0.5]),
                    "nan" => Ok(vec![f64::NAN; documents.len()]),
                    _ => Ok((0..documents.len()).map(|index| index as f64).collect()),
                }
            })
        }),
    );
    (TextModels::fixed(None, Some(Arc::new(reranker))), calls)
}

fn none() -> TextModels {
    TextModels::none()
}

#[test]
fn config_defaults_rescore_twenty_and_promote_five() {
    let config = RerankConfig::from_lookup(|_| None);
    assert!(config.enabled);
    assert_eq!(config.candidates, 20);
    assert_eq!(config.promote, 5);
    assert_eq!(
        config.timeout,
        Duration::from_millis(DEFAULT_RERANK_TIMEOUT_MS)
    );
}

#[test]
fn config_reads_switch_and_clamps_numbers() {
    let config = RerankConfig::from_lookup(|key| match key {
        RERANK_ENV => Some("off".into()),
        RERANK_TIMEOUT_ENV => Some("1".into()),
        RERANK_CANDIDATES_ENV => Some("500".into()),
        RERANK_PROMOTE_ENV => Some("900".into()),
        _ => None,
    });
    assert!(!config.enabled);
    assert_eq!(config.timeout, Duration::from_millis(50));
    assert_eq!(config.candidates, MAX_RERANK_CANDIDATES);
    assert_eq!(config.promote, MAX_RERANK_CANDIDATES);
    let garbled = RerankConfig::from_lookup(|key| match key {
        RERANK_ENV => Some("maybe".into()),
        RERANK_PROMOTE_ENV => Some("abc".into()),
        _ => None,
    });
    assert!(garbled.enabled);
    assert_eq!(garbled.promote, DEFAULT_RERANK_PROMOTE);
}

#[test]
fn candidate_text_joins_title_and_first_body_field() {
    assert_eq!(
        candidate_text(&item("a", "Title", "Summary", 0.0)),
        "Title: Summary"
    );
    assert_eq!(
        candidate_text(&json!({"title": "", "snippet": "only snippet"})),
        "only snippet"
    );
    assert_eq!(candidate_text(&json!({"title": "bare"})), "bare");
    let long = "가".repeat(RERANK_DOCUMENT_CHARS * 2);
    assert_eq!(
        candidate_text(&json!({"text": long})).chars().count(),
        RERANK_DOCUMENT_CHARS
    );
}

#[test]
fn promoted_candidates_lead_and_the_rest_keep_fusion_order() {
    let mut matches = sample(8);
    let scores = [0.1, 0.9, 0.2, 0.95, 0.3, 0.0];
    let promoted = apply_rerank_scores(&mut matches, &scores, 3);
    assert_eq!(promoted, vec!["n3", "n1", "n4"]);
    assert_eq!(
        ids(&matches),
        vec!["n3", "n1", "n4", "n0", "n2", "n5", "n6", "n7"]
    );
    assert_eq!(matches[0]["rerank_score"], json!(0.95));
    assert_eq!(matches[0]["rerank_promoted"], json!(true));
    assert_eq!(matches[3]["rerank_promoted"], json!(false));
    assert!(matches[6].get("rerank_score").is_none());
    assert_eq!(matches[0]["score"], sample(8)[3]["score"]);
}

#[test]
fn ties_keep_fusion_order_and_empty_scores_change_nothing() {
    let mut matches = sample(4);
    let promoted = apply_rerank_scores(&mut matches, &[0.5, 0.5, 0.5, 0.5], 2);
    assert_eq!(promoted, vec!["n0", "n1"]);
    let mut untouched = sample(3);
    assert!(apply_rerank_scores(&mut untouched, &[], 3).is_empty());
    assert_eq!(ids(&untouched), vec!["n0", "n1", "n2"]);
}

#[tokio::test]
async fn disabled_or_missing_reranker_keeps_rrf_order() {
    let mut matches = sample(5);
    let off = RerankConfig {
        enabled: false,
        ..RerankConfig::default()
    };
    let outcome = rerank_matches(&none(), "query", &mut matches, &off).await;
    assert_eq!(outcome.reason.as_deref(), Some("rerank_disabled"));
    let outcome = rerank_matches(&none(), "query", &mut matches, &RerankConfig::default()).await;
    assert!(!outcome.applied);
    assert_eq!(outcome.strategy, STRATEGY_RRF);
    assert_eq!(outcome.reason.as_deref(), Some("rerank_unavailable"));
    let mut single = sample(1);
    let outcome = rerank_matches(&none(), "query", &mut single, &RerankConfig::default()).await;
    assert_eq!(outcome.reason.as_deref(), Some("rerank_too_few_candidates"));
    assert_eq!(ids(&matches), vec!["n0", "n1", "n2", "n3", "n4"]);
}

#[tokio::test]
async fn cross_encoder_scores_promote_the_best_of_the_top_twenty() {
    let (seam, calls) = spawn("ok", Duration::ZERO);
    let mut report = json!({"query": "q", "matches": sample(25)});
    let outcome = rerank_report(&seam, "q", &mut report, &RerankConfig::default()).await;
    assert!(outcome.applied, "{outcome:?}");
    assert_eq!(outcome.strategy, STRATEGY_CROSS_ENCODER);
    assert_eq!(outcome.candidates, 20);
    assert_eq!(outcome.promoted, vec!["n19", "n18", "n17", "n16", "n15"]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let order = ids(report["matches"].as_array().unwrap());
    assert_eq!(&order[..6], &["n19", "n18", "n17", "n16", "n15", "n0"]);
    assert_eq!(order.len(), 25);
    assert_eq!(report["rerank"]["applied"], json!(true));
    assert_eq!(
        report["rerank"]["model_id"],
        json!("cross-encoder:BAAI/bge-reranker-v2-m3")
    );
}

#[tokio::test]
async fn a_slow_reranker_times_out_into_rrf_order() {
    let (seam, _calls) = spawn("ok", Duration::from_millis(600));
    let config = RerankConfig {
        timeout: Duration::from_millis(80),
        ..RerankConfig::default()
    };
    let mut report = json!({"matches": sample(6)});
    let started = Instant::now();
    let outcome = rerank_report(&seam, "q", &mut report, &config).await;
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(!outcome.applied);
    let reason = outcome.reason.unwrap();
    assert!(
        reason.starts_with("rerank_timeout") || reason.starts_with("rerank_failed"),
        "{reason}"
    );
    assert_eq!(
        ids(report["matches"].as_array().unwrap()),
        vec!["n0", "n1", "n2", "n3", "n4", "n5"]
    );
    assert_eq!(report["rerank"]["strategy"], json!("rrf"));
}

#[tokio::test]
async fn unavailable_or_malformed_replies_fall_back_to_rrf() {
    for (mode, prefix) in [
        ("unavailable", "rerank_failed"),
        ("short", "rerank_invalid"),
        ("nan", "rerank_invalid"),
    ] {
        let (seam, _calls) = spawn(mode, Duration::ZERO);
        let mut matches = sample(4);
        let outcome = rerank_matches(&seam, "q", &mut matches, &RerankConfig::default()).await;
        assert!(!outcome.applied, "{mode}");
        assert!(outcome.reason.unwrap().starts_with(prefix), "{mode}");
        assert_eq!(ids(&matches), vec!["n0", "n1", "n2", "n3"]);
    }
}

#[tokio::test]
async fn reports_without_matches_only_gain_a_rerank_block() {
    let mut report = json!({"detail": "none"});
    let outcome = rerank_report(&none(), "q", &mut report, &RerankConfig::default()).await;
    assert!(!outcome.applied);
    assert!(report.get("matches").is_none());
    assert_eq!(report["rerank"]["applied"], json!(false));
    let mut blank = json!({"matches": [{"id": "a"}, {"id": "b"}]});
    let (seam, calls) = spawn("ok", Duration::ZERO);
    let outcome = rerank_report(&seam, "q", &mut blank, &RerankConfig::default()).await;
    assert_eq!(
        outcome.reason.as_deref(),
        Some("rerank_candidates_without_text")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn the_shared_candidate_rules_match_what_the_seam_call_enforces() {
    let config = RerankConfig::default();
    assert_eq!(rerank_candidate_count("q", &sample(30), &config), Ok(20));
    assert_eq!(rerank_candidate_count("q", &sample(3), &config), Ok(3));
    assert_eq!(
        rerank_candidate_count("q", &sample(1), &config),
        Err("rerank_too_few_candidates")
    );
    assert_eq!(
        rerank_candidate_count("  ", &sample(3), &config),
        Err("rerank_too_few_candidates")
    );
    let off = RerankConfig {
        enabled: false,
        ..config
    };
    assert_eq!(
        rerank_candidate_count("q", &sample(3), &off),
        Err("rerank_disabled")
    );
    assert_eq!(
        rerank_candidate_documents(&sample(2), 5).map(|docs| docs.len()),
        Ok(2)
    );
    assert_eq!(
        rerank_candidate_documents(&[json!({"id": "a"}), json!({"id": "b"})], 2),
        Err("rerank_candidates_without_text")
    );
}

#[test]
fn conflict_queries_keep_the_provisional_peer_of_the_scoped_alias() {
    let mut results = vec![
        serde_json::json!({"title":"Orion (오리온) Policy","score":1.0}),
        serde_json::json!({"title":"Other Draft","score":0.7}),
        serde_json::json!({"title":"Orion Draft","score":0.1}),
    ];
    super::rank_source_status("오리온 정책의 충돌", &mut results);
    assert_eq!(results[1]["title"], "Orion Draft");
    assert_eq!(results[2]["score"], 0.7);
    super::rank_source_status("Orion policy", &mut results);
    assert!(results[1]["score"].as_f64().expect("score") < 0.5);
}

fn scored(id: &str, score: f64, channels: Value) -> Value {
    json!({"id": id, "title": id, "summary": "s", "score": score, "source_scores": channels})
}

#[tokio::test]
async fn a_clear_order_is_left_alone_unless_the_model_is_always_asked() {
    let clear = vec![
        scored(
            "a",
            0.8,
            json!({"keyword": 1.0, "vector": 0.7, "graph": 1.0}),
        ),
        scored("b", 0.4, json!({"keyword": 0.5, "vector": 0.6})),
        scored("c", 0.1, json!({"keyword": 0.1})),
    ];
    let (models, calls) = spawn("ok", Duration::ZERO);
    let config = RerankConfig::from_lookup(|_| None);
    let mut matches = clear.clone();
    let outcome = rerank_matches(&models, "q", &mut matches, &config).await;
    assert_eq!(outcome.reason.as_deref(), Some(RERANK_NOT_NEEDED));
    assert_eq!(
        (calls.load(Ordering::SeqCst), ids(&matches)),
        (0, ids(&clear))
    );

    let always = RerankConfig::from_lookup(|key| (key == RERANK_ENV).then(|| "Always".into()));
    assert!(always.enabled && always.always);
    let outcome = rerank_matches(&models, "q", &mut matches, &always).await;
    assert!(outcome.applied);
    assert_ne!(ids(&matches), ids(&clear));
}

#[test]
fn a_close_or_disputed_or_single_channel_lead_is_not_clear() {
    let config = RerankConfig::from_lookup(|_| None);
    let asked = |first: Value, second: Value| {
        let last = scored("c", 0.1, json!({}));
        rerank_candidate_count("q", &[first, second, last], &config).is_ok()
    };
    let next = scored("b", 0.4, json!({"keyword": 0.5, "vector": 0.6}));
    let strong = json!({"keyword": 1.0, "vector": 0.7});
    assert!(!asked(scored("a", 0.8, strong.clone()), next.clone()));
    assert!(asked(scored("a", 0.45, strong), next.clone()));
    assert!(asked(
        scored("a", 0.8, json!({"keyword": 1.0, "vector": 0.5})),
        next.clone()
    ));
    assert!(asked(
        scored("a", 0.8, json!({"keyword": 1.0})),
        scored("b", 0.4, json!({}))
    ));
    let two = [
        scored("a", 0.8, json!({"keyword": 1.0, "vector": 0.7})),
        next.clone(),
    ];
    assert_eq!(rerank_candidate_count("q", &two, &config), Ok(2));
    assert!(asked(scored("a", 0.0, json!({})), next));
}
