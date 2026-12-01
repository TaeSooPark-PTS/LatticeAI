use std::collections::BTreeMap;
use std::path::Path;

use lattice_harness_api::ids::ChunkId;
use lattice_harness_api::retrieval::{
    EmbedKind, Embedder, Reranker, RetrievalChannel, RetrievedChunk,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_rag::embed::IndexedEmbedder;
use lattice_rag::onnx::fixture::{
    embedding_model, reranker_model, word_level_tokenizer, FixtureModel,
};
use lattice_rag::onnx::{
    activate, active_dir, models_root, read_active, setup_model, sha256_hex, ModelFetcher,
    ModelKind, ModelSpec, OrtEmbedder, OrtReranker, Pooling, ProviderPreference, SetupFile,
    MODEL_FILE, TOKENIZER_FILE,
};

const WORDS: [&str; 8] = [
    "query", ":", "passage", "alpha", "beta", "gamma", "delta", "omega",
];
const DIM: usize = 4;

fn vocab_size() -> usize {
    WORDS.len() + 2
}

fn table() -> Vec<f32> {
    (0..vocab_size() * DIM)
        .map(|index| ((index * 7 + 3) % 11) as f32 - 5.0)
        .collect()
}

fn row(word: &str) -> Vec<f32> {
    let id = WORDS.iter().position(|w| *w == word).expect("word") + 2;
    table()[id * DIM..(id + 1) * DIM].to_vec()
}

fn expected(words: &[&str]) -> Vec<f32> {
    let mut sum = [0.0_f32; DIM];
    for word in words {
        for (total, value) in sum.iter_mut().zip(row(word)) {
            *total += value;
        }
    }
    let count = words.len() as f32;
    let mean: Vec<f32> = sum.iter().map(|value| value / count).collect();
    let norm = mean.iter().map(|v| v * v).sum::<f32>().sqrt();
    mean.iter().map(|v| v / norm).collect()
}

fn close(left: &[f32], right: &[f32]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| (a - b).abs() < 1e-3)
}

fn embedding_fixture(dir: &Path) {
    let model = embedding_model(&table(), vocab_size(), DIM);
    let tokenizer = word_level_tokenizer(&WORDS);
    FixtureModel {
        name: "tiny-embed",
        kind: ModelKind::Embedding,
        dimensions: DIM,
        query_prefix: "query: ",
        document_prefix: "passage: ",
        model: &model,
        tokenizer: &tokenizer,
    }
    .write(dir)
    .expect("fixture");
}

fn reranker_weights() -> Vec<f32> {
    let mut weights = vec![0.0_f32; vocab_size()];
    for (word, weight) in [
        ("alpha", 0.5),
        ("beta", 2.0),
        ("gamma", 1.0),
        ("delta", -1.0),
    ] {
        weights[WORDS.iter().position(|w| *w == word).expect("word") + 2] = weight;
    }
    weights
}

fn reranker_fixture(dir: &Path) {
    let model = reranker_model(&reranker_weights());
    let tokenizer = word_level_tokenizer(&WORDS);
    FixtureModel {
        name: "tiny-rerank",
        kind: ModelKind::Reranker,
        dimensions: 0,
        query_prefix: "",
        document_prefix: "",
        model: &model,
        tokenizer: &tokenizer,
    }
    .write(dir)
    .expect("fixture");
}

fn chunk(id: &str, text: &str) -> RetrievedChunk {
    RetrievedChunk {
        chunk_id: ChunkId::new(id),
        parent_id: None,
        source: id.into(),
        context_header: String::new(),
        text: text.into(),
        fused_score: 0.0,
        channel_scores: Vec::new(),
        tokens: 1,
    }
}

#[tokio::test]
async fn embeddings_have_declared_dimension_unit_norm_and_prefixes() {
    let dir = tempfile::tempdir().expect("tempdir");
    embedding_fixture(dir.path());
    let embedder = OrtEmbedder::open(dir.path(), ProviderPreference::Auto).expect("open");
    assert_eq!(embedder.dimensions(), DIM);
    let report = embedder.report();
    assert!(["coreml", "directml", "cpu"].contains(&report.provider.as_str()));
    if cfg!(any(target_os = "macos", windows)) && report.provider == "cpu" {
        assert!(
            report.fallback.is_some(),
            "accelerator fallback must be reported"
        );
    }
    eprintln!("onnx provider: {report:?}");
    let texts = vec![
        "alpha beta".to_string(),
        "gamma".to_string(),
        "alpha omega delta".to_string(),
    ];
    let first = embedder
        .embed(texts.clone(), EmbedKind::Document)
        .await
        .expect("embed");
    let second = embedder
        .embed(texts, EmbedKind::Document)
        .await
        .expect("embed");
    assert_eq!(first.len(), 3);
    for (a, b) in first.iter().zip(&second) {
        assert_eq!(a.len(), DIM);
        let norm = a.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-4, "norm {norm}");
        assert_eq!(a, b);
    }
    assert!(close(
        &first[0],
        &expected(&["passage", ":", "alpha", "beta"])
    ));
    assert!(close(&first[1], &expected(&["passage", ":", "gamma"])));
    let query = embedder
        .embed(vec!["alpha beta".into()], EmbedKind::Query)
        .await
        .expect("query");
    assert!(close(
        &query[0],
        &expected(&["query", ":", "alpha", "beta"])
    ));
    assert!(!close(&query[0], &first[0]));
    assert!(embedder
        .embed(Vec::new(), EmbedKind::Query)
        .await
        .expect("empty")
        .is_empty());
    assert_eq!(embedder.index_model_id(), "onnx:tiny-embed:4");
    assert!(!embedder.is_hash_fallback());
}

#[tokio::test]
async fn cpu_provider_matches_the_preferred_provider() {
    let dir = tempfile::tempdir().expect("tempdir");
    embedding_fixture(dir.path());
    let cpu = OrtEmbedder::open(dir.path(), ProviderPreference::Cpu).expect("cpu");
    assert_eq!(cpu.report().provider, "cpu");
    assert!(cpu.report().fallback.is_none());
    let auto = OrtEmbedder::open(dir.path(), ProviderPreference::Auto).expect("auto");
    let texts = vec!["beta gamma delta".to_string()];
    let a = cpu
        .embed(texts.clone(), EmbedKind::Query)
        .await
        .expect("cpu embed");
    let b = auto
        .embed(texts, EmbedKind::Query)
        .await
        .expect("auto embed");
    assert!(close(&a[0], &b[0]));
    assert!(close(
        &a[0],
        &expected(&["query", ":", "beta", "gamma", "delta"])
    ));
}

#[tokio::test]
async fn reranker_orders_by_score_and_honours_top_k() {
    let dir = tempfile::tempdir().expect("tempdir");
    reranker_fixture(dir.path());
    let reranker = OrtReranker::open(dir.path(), ProviderPreference::Auto).expect("open");
    let scores = reranker
        .score_blocking("alpha", &["delta".into(), "beta".into(), "gamma".into()])
        .expect("scores");
    assert!(scores[1] > scores[2] && scores[2] > scores[0]);
    let chunks = vec![
        chunk("d", "delta"),
        chunk("b", "beta"),
        chunk("g", "gamma"),
        chunk("o", "omega"),
    ];
    let ranked = reranker
        .rerank("alpha", chunks.clone(), 2)
        .await
        .expect("rerank");
    let ids: Vec<&str> = ranked.iter().map(|c| c.chunk_id.as_str()).collect();
    assert_eq!(ids, vec!["b", "g"]);
    let score = ranked[0].channel_scores.last().expect("score");
    assert_eq!(score.channel, RetrievalChannel::Rerank);
    assert_eq!(score.rank, 1);
    let all = reranker.rerank("alpha", chunks, 10).await.expect("rerank");
    let ids: Vec<&str> = all.iter().map(|c| c.chunk_id.as_str()).collect();
    assert_eq!(ids, vec!["b", "g", "o", "d"]);
    let tied = reranker
        .rerank("alpha", vec![chunk("x", "omega"), chunk("y", "omega")], 2)
        .await
        .expect("tied");
    assert_eq!(tied[0].chunk_id.as_str(), "x");
    assert!(OrtEmbedder::open(dir.path(), ProviderPreference::Cpu).is_err());
}

#[test]
fn sha_mismatch_refuses_load() {
    let dir = tempfile::tempdir().expect("tempdir");
    embedding_fixture(dir.path());
    let path = dir.path().join(MODEL_FILE);
    let mut bytes = std::fs::read(&path).expect("model");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(&path, bytes).expect("tamper");
    let error = OrtEmbedder::open(dir.path(), ProviderPreference::Cpu).expect_err("refused");
    assert!(!error.is_transient());
    assert!(
        error.to_string().contains("sha256 mismatch for model.onnx"),
        "{error}"
    );
    let missing =
        OrtEmbedder::open(&dir.path().join("absent"), ProviderPreference::Cpu).expect_err("absent");
    assert!(matches!(missing, HarnessError::Unsupported { .. }));
}

struct MapFetcher {
    files: BTreeMap<String, Vec<u8>>,
}

impl ModelFetcher for MapFetcher {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        Box::pin(async move {
            let bytes = self
                .files
                .get(url)
                .ok_or_else(|| HarnessError::backend("fetch", format!("404 {url}"), false))?;
            std::fs::write(destination, bytes)
                .map_err(|e| HarnessError::internal(e.to_string()))?;
            Ok(bytes.len() as u64)
        })
    }
}

fn spec(tokenizer: &str, model_sha: String) -> ModelSpec {
    ModelSpec {
        name: "tiny-embed".into(),
        kind: ModelKind::Embedding,
        dimensions: DIM,
        max_length: 64,
        pooling: Pooling::Mean,
        query_prefix: "query: ".into(),
        document_prefix: "passage: ".into(),
        output: None,
        text_output: None,
        image: None,
        caption: None,
        generation: None,
        files: vec![
            SetupFile {
                path: MODEL_FILE.into(),
                url: "mem://model".into(),
                sha256: model_sha,
                size: None,
            },
            SetupFile {
                path: TOKENIZER_FILE.into(),
                url: "mem://tokenizer".into(),
                sha256: sha256_hex(tokenizer.as_bytes()),
                size: None,
            },
        ],
    }
}

#[tokio::test]
async fn setup_verifies_hashes_and_installs_atomically() {
    let data = tempfile::tempdir().expect("tempdir");
    let root = models_root(data.path());
    let model = embedding_model(&table(), vocab_size(), DIM);
    let tokenizer = word_level_tokenizer(&WORDS);
    let fetcher = MapFetcher {
        files: BTreeMap::from([
            ("mem://model".to_string(), model.clone()),
            (
                "mem://tokenizer".to_string(),
                tokenizer.clone().into_bytes(),
            ),
        ]),
    };
    let bad = spec(&tokenizer, "0".repeat(64));
    let error = setup_model(&bad, &root, &fetcher)
        .await
        .expect_err("mismatch");
    assert!(!error.is_transient());
    assert!(error.to_string().contains("sha256 mismatch"));
    assert!(!root.join("tiny-embed").exists());
    let leftovers: Vec<_> = std::fs::read_dir(&root).expect("root").collect();
    assert!(leftovers.is_empty(), "staging left behind");
    let good = spec(&tokenizer, sha256_hex(&model));
    let report = setup_model(&good, &root, &fetcher).await.expect("setup");
    assert!(!report.replaced);
    assert_eq!(report.bytes as usize, model.len() + tokenizer.len());
    assert!(active_dir(data.path(), ModelKind::Embedding).is_err());
    activate(&root, ModelKind::Embedding, "tiny-embed").expect("activate");
    assert_eq!(
        read_active(&root).expect("active").embedding.as_deref(),
        Some("tiny-embed")
    );
    let dir = active_dir(data.path(), ModelKind::Embedding).expect("dir");
    let embedder = OrtEmbedder::open(&dir, ProviderPreference::Cpu).expect("open installed");
    let vectors = embedder
        .embed(vec!["alpha".into()], EmbedKind::Document)
        .await
        .expect("embed");
    assert!(close(&vectors[0], &expected(&["passage", ":", "alpha"])));
    let again = setup_model(&good, &root, &fetcher)
        .await
        .expect("reinstall");
    assert!(again.replaced);
    let error = setup_model(&bad, &root, &fetcher)
        .await
        .expect_err("mismatch");
    assert!(error.to_string().contains("sha256 mismatch"));
    assert!(OrtEmbedder::open(&dir, ProviderPreference::Cpu).is_ok());
    let names: Vec<String> = std::fs::read_dir(&root)
        .expect("root")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(names
        .iter()
        .all(|name| !name.starts_with(".staging") && !name.starts_with(".previous")));
}

#[tokio::test]
async fn setup_rejects_unsafe_specs() {
    let data = tempfile::tempdir().expect("tempdir");
    let root = models_root(data.path());
    let fetcher = MapFetcher {
        files: BTreeMap::new(),
    };
    let mut escaping = spec("", "0".repeat(64));
    escaping.files[0].path = "../model.onnx".into();
    assert!(matches!(
        setup_model(&escaping, &root, &fetcher).await,
        Err(HarnessError::InvalidInput { .. })
    ));
    let mut named = spec("", "0".repeat(64));
    named.name = "../evil".into();
    assert!(setup_model(&named, &root, &fetcher).await.is_err());
    let mut missing = spec("", "0".repeat(64));
    missing.files.pop();
    assert!(setup_model(&missing, &root, &fetcher).await.is_err());
}
