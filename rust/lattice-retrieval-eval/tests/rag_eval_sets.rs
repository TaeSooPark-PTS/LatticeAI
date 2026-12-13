use std::path::PathBuf;

use lattice_retrieval_eval::rag_eval_chat::{
    evaluate_chat_path, process_flags_overridden, ChatPathEvalReport,
};
use lattice_retrieval_eval::rag_eval_dataset::{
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
