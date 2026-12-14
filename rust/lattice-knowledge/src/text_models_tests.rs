use super::*;

struct StubEmbedder {
    dimensions: usize,
    rows: Option<Vec<Vec<f64>>>,
}

impl TextEmbedder for StubEmbedder {
    fn provider(&self) -> String {
        "onnx".into()
    }

    fn model_id(&self) -> String {
        format!("onnx:stub:{}", self.dimensions)
    }

    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn embed(
        &self,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> ModelFuture<'_, Result<Vec<Vec<f64>>, TextModelError>> {
        let rows = self.rows.clone();
        let dimensions = self.dimensions;
        Box::pin(async move {
            if let Some(rows) = rows {
                return Ok(rows);
            }
            let marker = if purpose == TextPurpose::Query {
                1.0
            } else {
                0.0
            };
            Ok(texts
                .iter()
                .map(|text| {
                    let mut row = vec![0.0; dimensions];
                    row[0] = text.len() as f64;
                    row[dimensions - 1] = marker;
                    row
                })
                .collect())
        })
    }
}

struct StubReranker {
    broken: bool,
}

impl TextReranker for StubReranker {
    fn model_id(&self) -> String {
        "onnx:rerank-stub".into()
    }

    fn score(
        &self,
        _query: String,
        documents: Vec<String>,
    ) -> ModelFuture<'_, Result<Vec<f64>, TextModelError>> {
        let broken = self.broken;
        Box::pin(async move {
            if broken {
                return Ok(vec![f64::NAN; documents.len()]);
            }
            Ok(documents.iter().map(|doc| doc.len() as f64).collect())
        })
    }
}

fn unconfigured(models: TextModels) -> TextModels {
    models.with_configured_embedding(false)
}

#[tokio::test]
async fn nothing_installed_reports_unavailable() {
    let models = unconfigured(TextModels::none());
    assert!(!models.is_installed());
    assert!(!models.has_embedder().await);
    let error = models
        .embed(&["a".to_string()], TextPurpose::Passage)
        .await
        .expect_err("no embedder");
    assert!(error.is_unavailable());
    assert!(!error.is_transient());
    assert!(error.to_string().contains(EMBEDDING_UNAVAILABLE));
    let error = models
        .rerank("q", &["a".to_string()])
        .await
        .expect_err("no reranker");
    assert!(error.is_unavailable());
}

#[tokio::test]
async fn installed_embedder_yields_native_contract() {
    let models = unconfigured(TextModels::fixed(
        Some(Arc::new(StubEmbedder {
            dimensions: 3,
            rows: None,
        })),
        None,
    ));
    assert!(models.has_embedder().await);
    let batch = models
        .embed(&["ab".to_string(), "abc".to_string()], TextPurpose::Query)
        .await
        .expect("embed");
    assert_eq!(batch.model_id(), "onnx:stub:3");
    assert_eq!(batch.dimension(), 3);
    assert_eq!(batch.contract.provider, "onnx");
    assert!(batch.contract.is_semantic());
    assert!(!batch.is_hash_fallback());
    assert_eq!(batch.vectors[1], vec![3.0, 0.0, 1.0]);
    assert_eq!(batch.payload()["dim"], 3);
    assert_eq!(batch.payload()["model_id"], "onnx:stub:3");
    let empty = models
        .embed(&[], TextPurpose::Passage)
        .await
        .expect("empty");
    assert!(empty.vectors.is_empty());
    assert_eq!(TextPurpose::parse(" QUERY "), TextPurpose::Query);
    assert_eq!(TextPurpose::parse("passage"), TextPurpose::Passage);
}

#[tokio::test]
async fn malformed_vectors_are_refused() {
    for rows in [
        vec![vec![1.0, 2.0]],
        vec![vec![1.0, f64::NAN, 0.0]],
        vec![vec![1.0, 2.0, 3.0], vec![1.0, 2.0, 3.0]],
    ] {
        let models = unconfigured(TextModels::fixed(
            Some(Arc::new(StubEmbedder {
                dimensions: 3,
                rows: Some(rows),
            })),
            None,
        ));
        let error = models
            .embed(&["x".to_string()], TextPurpose::Passage)
            .await
            .expect_err("malformed");
        assert!(!error.is_unavailable());
    }
}

#[tokio::test]
async fn reranker_scores_are_checked() {
    let models = TextModels::fixed(None, Some(Arc::new(StubReranker { broken: false })));
    let scored = models
        .rerank("q", &["a".to_string(), "abc".to_string()])
        .await
        .expect("scores");
    assert_eq!(scored.model_id, "onnx:rerank-stub");
    assert_eq!(scored.scores, vec![1.0, 3.0]);
    let broken = TextModels::fixed(None, Some(Arc::new(StubReranker { broken: true })));
    assert!(broken.rerank("q", &["a".to_string()]).await.is_err());
    assert!(format!("{broken:?}").contains("TextModels"));
    assert!(TextModelError::failed("x", true).is_transient());
}

#[tokio::test]
async fn closure_models_run_their_closures() {
    let embedder = FnEmbedder::new(
        "onnx",
        "onnx:fn:2",
        2,
        Arc::new(|texts: Vec<String>, _purpose| {
            Box::pin(async move { Ok(texts.iter().map(|_| vec![0.6, 0.8]).collect()) })
        }),
    );
    let reranker = FnReranker::new(
        "onnx:fn-rerank",
        Arc::new(|_query, documents: Vec<String>| {
            Box::pin(async move { Ok(documents.iter().map(|_| 0.5).collect()) })
        }),
    );
    let models = unconfigured(TextModels::fixed(
        Some(Arc::new(embedder)),
        Some(Arc::new(reranker)),
    ));
    let batch = models
        .embed(&["x".to_string()], TextPurpose::Passage)
        .await
        .expect("embed");
    assert_eq!(batch.vectors, vec![vec![0.6, 0.8]]);
    let scored = models.rerank("q", &["d".to_string()]).await.expect("score");
    assert_eq!(scored.scores, vec![0.5]);
}
