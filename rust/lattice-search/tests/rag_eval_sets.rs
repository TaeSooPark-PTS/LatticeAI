use std::path::PathBuf;

use lattice_search::eval::rag_eval_chat::{
    evaluate_chat_path, evaluate_chat_path_with, process_flags_overridden, ChatEvalOptions,
    ChatPathEvalReport, RerankRequestRecord, RerankScores,
};
use lattice_search::eval::rag_eval_dataset::{
    load_versioned_dataset, UpdatedAtMode, VersionedRagDataset,
};
use serde_json::Value;

const SETS: [&str; 3] = ["rag_eval_v1", "rag_eval_ko_v1", "rag_eval_longdoc_v1"];

fn datasets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../datasets")
}

fn load(name: &str) -> VersionedRagDataset {
    assert!(
        process_flags_overridden().is_empty(),
        "unset {:?} to run the pinned chat-path evaluation",
        process_flags_overridden()
    );
    load_versioned_dataset(&datasets_dir().join(format!("{name}.json")))
        .unwrap_or_else(|error| panic!("load {name}: {error}"))
}

fn baseline() -> Value {
    let raw = std::fs::read_to_string(datasets_dir().join("rag_eval_baseline.json"))
        .expect("read rag_eval_baseline.json");
    serde_json::from_str(&raw).expect("parse rag_eval_baseline.json")
}

fn floor(baseline: &Value, set: &str, metric: &str) -> f64 {
    baseline["floors"]["hash"][set][metric]
        .as_f64()
        .unwrap_or_else(|| panic!("baseline has no hash floor for {set}.{metric}"))
}

fn measured(report: &ChatPathEvalReport, metric: &str) -> f64 {
    match metric {
        "recall_at_5" => report.recall_at_5,
        "mrr" => report.mrr,
        "ndcg_at_10" => report.ndcg_at_10,
        other => panic!("unknown metric {other}"),
    }
}

#[test]
fn the_korean_and_long_document_sets_load_with_their_declared_shape() {
    for name in ["rag_eval_ko_v1", "rag_eval_longdoc_v1"] {
        let dataset = load(name);
        assert_eq!(dataset.documents.len(), dataset.total_documents, "{name}");
        assert!(dataset.queries.len() >= 24, "{name}");
        let ids: std::collections::BTreeSet<&str> = dataset
            .documents
            .iter()
            .map(|doc| doc.doc_id.as_str())
            .collect();
        for query in &dataset.queries {
            for id in query
                .supporting_span_doc_ids
                .iter()
                .chain(&query.forbidden_or_trap_doc_ids)
            {
                assert!(ids.contains(id.as_str()), "{name}:{} names {id}", query.id);
            }
        }
    }
    let korean = load("rag_eval_ko_v1");
    assert!(korean
        .queries
        .iter()
        .all(|query| query.query.chars().any(|c| ('가'..='힣').contains(&c))));
    let long = load("rag_eval_longdoc_v1");
    assert!(long
        .documents
        .iter()
        .any(|doc| doc.text.chars().count() > 2_000));
}

#[test]
fn every_set_clears_its_committed_hash_floor() {
    let baseline = baseline();
    for name in SETS {
        let dataset = load(name);
        let report = evaluate_chat_path(&dataset, UpdatedAtMode::ValidFrom).expect("evaluate");
        eprintln!(
            "{name}: recall@5={:.4} mrr={:.4} ndcg@10={:.4} leaks={}",
            report.recall_at_5, report.mrr, report.ndcg_at_10, report.workspace_boundary_leaks
        );
        assert_eq!(report.workspace_boundary_leaks, 0, "{name}");
        for metric in ["recall_at_5", "mrr", "ndcg_at_10"] {
            let floor = floor(&baseline, name, metric);
            let value = measured(&report, metric);
            assert!(
                value + 1e-9 >= floor,
                "{name}.{metric} regressed: {value:.4} < floor {floor:.4}"
            );
        }
    }
}

/// Scores that put the right documents first and keep the order otherwise, better than any model.
fn perfect_scores(set: &VersionedRagDataset, asked: &[RerankRequestRecord]) -> RerankScores {
    asked
        .iter()
        .map(|record| {
            let right = expected(set, record);
            let scores = record
                .candidates
                .iter()
                .enumerate()
                .map(|(rank, item)| {
                    let base = if right.contains(&item.id) { 1.0 } else { 0.0 };
                    (item.id.clone(), base - rank as f64 / 1_000.0)
                })
                .collect();
            (record.key.clone(), scores)
        })
        .collect()
}

fn expected<'a>(set: &'a VersionedRagDataset, record: &RerankRequestRecord) -> &'a [String] {
    set.queries
        .iter()
        .find(|query| query.id == record.query_id)
        .map(|query| query.supporting_span_doc_ids.as_slice())
        .unwrap_or_default()
}

/// Compares asking the model only in doubt with always asking one that never errs.
fn spare_calls(name: &str) {
    let set = load(name);
    let run = |scores: Option<&RerankScores>, always| {
        evaluate_chat_path_with(
            &set,
            UpdatedAtMode::ValidFrom,
            ChatEvalOptions {
                embeddings: None,
                rerank_scores: scores,
                rerank_always: always,
            },
        )
        .expect("evaluation")
    };
    let (without, all) = run(None, true);
    let perfect = perfect_scores(&set, &all);
    let (best, _) = run(Some(&perfect), true);
    let (sparing, asked) = run(Some(&perfect), false);
    let needless: Vec<&str> = all
        .iter()
        .filter(|record| expected(&set, record).contains(&record.candidates[0].id))
        .map(|record| record.key.as_str())
        .collect();
    let kept = asked
        .iter()
        .filter(|record| needless.contains(&record.key.as_str()))
        .count();
    let saved = 1.0 - kept as f64 / needless.len() as f64;
    println!(
        "{name}: {} of {} calls made, {saved:.2} of {} needless ones saved; \
         recall@5 {:.3} of {:.3}, nDCG@10 {:.3} of {:.3}, {:.3} without a model",
        asked.len(),
        all.len(),
        needless.len(),
        sparing.recall_at_5,
        best.recall_at_5,
        sparing.ndcg_at_10,
        best.ndcg_at_10,
        without.ndcg_at_10,
    );
    assert!(saved >= 0.5, "{name}: {saved}");
    assert!(sparing.recall_at_5 >= best.recall_at_5 - 0.01, "{name}");
    let (gain, possible) = (
        sparing.ndcg_at_10 - without.ndcg_at_10,
        best.ndcg_at_10 - without.ndcg_at_10,
    );
    assert!(gain >= possible / 2.0, "{name}: {gain} of {possible}");
}

#[test]
fn the_reranker_rests_where_the_order_is_clear_and_no_document_is_lost() {
    std::thread::scope(|scope| {
        for name in SETS {
            scope.spawn(move || spare_calls(name));
        }
    });
}
