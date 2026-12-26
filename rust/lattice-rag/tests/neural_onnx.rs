use lattice_harness_api::retrieval::EmbedKind;
use lattice_rag::onnx::{OrtEmbedder, OrtReranker, ProviderPreference};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lattice_search::eval::rag_eval_chat::{
    embedding_inputs, evaluate_chat_path, evaluate_chat_path_with, process_flags_overridden,
    ChatEvalOptions, RerankRequestRecord, RerankScores,
};
use lattice_search::eval::rag_eval_dataset::{
    load_versioned_dataset, EvalEmbeddings, UpdatedAtMode, VersionedRagDataset,
};

use serde_json::json;

const DIR_ENV: &str = "LATTICE_NEURAL_EVAL_DIR";
const MODES: [UpdatedAtMode; 2] = [UpdatedAtMode::Constant, UpdatedAtMode::ValidFrom];

fn write_json(path: &Path, value: &impl serde::Serialize) {
    std::fs::write(
        path,
        serde_json::to_string_pretty(value).expect("encode eval output"),
    )
    .expect("write eval output");
}

const EVAL_SETS: [&str; 3] = ["rag_eval_v1", "rag_eval_ko_v1", "rag_eval_longdoc_v1"];

fn named_dataset(name: &str) -> VersionedRagDataset {
    assert!(
        process_flags_overridden().is_empty(),
        "unset {:?} to run the pinned chat-path evaluation",
        process_flags_overridden()
    );
    let dataset_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../datasets/{name}.json"));
    load_versioned_dataset(&dataset_path).unwrap_or_else(|error| panic!("load {name}: {error}"))
}

fn pinned_dataset() -> VersionedRagDataset {
    named_dataset("rag_eval_v1")
}

fn eval_dir() -> PathBuf {
    PathBuf::from(std::env::var(DIR_ENV).expect(DIR_ENV))
}

fn embed(
    model: &OrtEmbedder,
    texts: BTreeMap<String, String>,
    kind: EmbedKind,
) -> BTreeMap<String, Vec<f64>> {
    let (ids, texts): (Vec<_>, Vec<_>) = texts.into_iter().unzip();
    let rows = model.embed_blocking(&texts, kind).expect("ONNX embedding");
    assert_eq!(ids.len(), rows.len());
    ids.into_iter()
        .zip(
            rows.into_iter()
                .map(|row| row.into_iter().map(f64::from).collect()),
        )
        .collect()
}

fn score_missing(model: &OrtReranker, records: &[RerankRequestRecord], scores: &mut RerankScores) {
    for record in records {
        if scores.contains_key(&record.key) {
            continue;
        }
        let texts: Vec<_> = record.candidates.iter().map(|c| c.text.clone()).collect();
        let values = model
            .score_blocking(&record.query, &texts)
            .expect("ONNX rerank");
        assert_eq!(texts.len(), values.len());
        assert!(values.iter().all(|v| v.is_finite()));
        scores.insert(
            record.key.clone(),
            record
                .candidates
                .iter()
                .map(|c| c.id.clone())
                .zip(values.into_iter().map(f64::from))
                .collect(),
        );
    }
}

#[test]
#[ignore = "requires installed SHA-256 verified embedding and reranker directories"]
fn run_verified_onnx() {
    let dir = eval_dir();
    let models = |key: &str| PathBuf::from(std::env::var_os(key).expect(key));
    let (embedder, reranker) = (
        models("LATTICE_EVAL_EMBEDDER"),
        models("LATTICE_EVAL_RERANKER"),
    );
    for name in EVAL_SETS {
        run_models(&dir.join(name), &embedder, &reranker, &named_dataset(name));
    }
}

fn run_models(dir: &Path, embed_dir: &Path, rank_dir: &Path, dataset: &VersionedRagDataset) {
    std::fs::create_dir_all(dir).expect("output directory");
    assert!(
        dir.read_dir().expect("read output").next().is_none(),
        "use a fresh evaluation directory"
    );
    let inputs = embedding_inputs(dataset);
    write_json(&dir.join("embedding_inputs.json"), &inputs);
    let encoder =
        OrtEmbedder::open(embed_dir, ProviderPreference::Auto).expect("verified embedding model");
    let ranker = OrtReranker::open(rank_dir, ProviderPreference::Auto).expect("verified reranker");
    let embeddings = EvalEmbeddings {
        model_id: format!("onnx:{}", encoder.manifest().name),
        documents: embed(&encoder, inputs.documents, EmbedKind::Document),
        queries: embed(&encoder, inputs.queries, EmbedKind::Query),
    };
    let dimensions = embeddings.validate().expect("finite consistent embeddings");
    assert_eq!(dimensions, encoder.manifest().dimensions);
    write_json(&dir.join("embeddings.json"), &embeddings);
    let mut candidates = BTreeMap::new();
    let mut scores = BTreeMap::new();
    let mut report = serde_json::Map::new();
    for mode in MODES {
        let label = format!("{mode:?}");
        let run = |rerank_scores: Option<&RerankScores>| {
            evaluate_chat_path_with(
                dataset,
                mode,
                ChatEvalOptions {
                    embeddings: Some(&embeddings),
                    rerank_scores,
                    rerank_always: false,
                },
            )
            .expect("neural retrieval")
        };
        let (neural, mut records) = run(None);
        candidates.insert(label.clone(), records.clone());
        write_json(&dir.join("candidates.json"), &candidates);
        let mut table = RerankScores::new();
        score_missing(&ranker, &records, &mut table);
        let (_, second) = run(Some(&table));
        records.extend(second.into_iter().filter(|r| !table.contains_key(&r.key)));
        score_missing(&ranker, &records, &mut table);
        let (reranked, used) = run(Some(&table));
        assert!(used.iter().all(|r| table.contains_key(&r.key)));
        let hash = evaluate_chat_path(dataset, mode).expect("baseline");
        report.insert(
            label.clone(),
            json!({"hash":hash,"neural":neural,"reranked":reranked}),
        );
        candidates.insert(label.clone(), records);
        scores.insert(label, table);
    }
    write_json(&dir.join("candidates.json"), &candidates);
    write_json(&dir.join("rerank_scores.json"), &scores);
    report.insert(
        "metadata".into(),
        json!({
            "dataset":dataset.dataset_version,
            "os":std::env::consts::OS,
            "arch":std::env::consts::ARCH,
            "dimensions":dimensions,
            "embedding":encoder.manifest(),
            "reranker":ranker.manifest(),
            "embedding_session":encoder.report(),
            "rerank_session":ranker.report(),
        }),
    );
    write_json(&dir.join("report.json"), &report);
}

#[test]
fn verified_fixture_pipeline_writes_replayable_scores() {
    use lattice_rag::onnx::{
        fixture::{embedding_model, reranker_model, word_level_tokenizer, FixtureModel},
        ModelKind,
    };
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let tokenizer = word_level_tokenizer(&["port", "owner"]);
    for (name, kind, model, dimensions) in [
        (
            "encoder",
            ModelKind::Embedding,
            embedding_model(&[1., 2., 2., 1., 3., 1., 1., 3.], 4, 2),
            2,
        ),
        (
            "ranker",
            ModelKind::Reranker,
            reranker_model(&[0., 1., 2., 3.]),
            1,
        ),
    ] {
        FixtureModel {
            name,
            kind,
            dimensions,
            query_prefix: "",
            document_prefix: "",
            model: &model,
            tokenizer: &tokenizer,
        }
        .write(&root.join(name))
        .expect("fixture");
    }
    let mut dataset = pinned_dataset();
    dataset.queries.truncate(3);
    dataset.total_queries = dataset.queries.len();
    let out = root.join("results");
    run_models(&out, &root.join("encoder"), &root.join("ranker"), &dataset);
    let read = |file: &str| {
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(out.join(file)).expect("read artifact"),
        )
        .expect("parse artifact")
    };
    let scores = read("rerank_scores.json");
    for mode in ["ValidFrom", "Constant"] {
        assert!(!scores[mode].as_object().expect("scores").is_empty());
        assert_eq!(
            read("report.json")[mode]["reranked"]["updated_at_mode"],
            mode
        );
    }
}
