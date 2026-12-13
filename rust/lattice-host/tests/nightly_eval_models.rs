use std::path::PathBuf;

use lattice_host::gateway::harness::model_setup::HttpModelFetcher;
use lattice_rag::onnx::catalog::recommended_spec;
use lattice_rag::onnx::setup_model;

const MODELS_ENV: &str = "LATTICE_EVAL_MODELS";
pub const EVAL_MODELS: [&str; 2] = ["all-minilm-l6-v2-q8", "ms-marco-minilm-l6-v2-q8"];

#[test]
fn the_nightly_models_are_pinned_catalog_entries() {
    for id in EVAL_MODELS {
        let spec = recommended_spec(id).unwrap_or_else(|| panic!("{id} left the catalog"));
        assert!(!spec.files.is_empty(), "{id}");
        assert!(
            spec.files.iter().all(|file| file.sha256.len() == 64),
            "{id} must stay SHA-256 pinned"
        );
    }
}

#[tokio::test]
#[ignore = "downloads the SHA-256 pinned embedder and reranker for the nightly RAG evaluation"]
async fn the_nightly_eval_models_are_installed() {
    let root = PathBuf::from(std::env::var_os(MODELS_ENV).expect(MODELS_ENV));
    let fetcher = HttpModelFetcher::new().expect("fetcher");
    for id in EVAL_MODELS {
        let spec = recommended_spec(id).expect(id);
        let report = setup_model(&spec, &root, &fetcher)
            .await
            .unwrap_or_else(|error| panic!("install {id}: {error}"));
        println!("{id} -> {}", report.directory);
    }
}
