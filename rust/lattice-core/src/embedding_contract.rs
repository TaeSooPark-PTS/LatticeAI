pub use lattice_inference::embedding_contract::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embeddings::LocalEmbeddingModel;

    #[test]
    fn embedding_index_contract_distinguishes_semantic_from_hash_and_validates_dims() {
        let hash = LocalEmbeddingModel::new(384).contract();
        assert!(hash.is_hash_fallback());
        assert!(!hash.is_semantic());
        assert_eq!(hash.provider, "hash");
        assert_eq!(hash.dimension, 384);
        assert_eq!(hash.index_version, DEFAULT_INDEX_VERSION);
        assert!(hash.validate_vector(&vec![0.0; 384]).is_ok());
        assert!(hash.validate_vector(&vec![0.0; 768]).is_err());

        let gemma = EmbeddingIndexContract::from_semantic(
            "huggingface",
            "huggingface:google/embeddinggemma-2:768",
            768,
        );
        assert!(gemma.is_semantic());
        assert!(!gemma.is_hash_fallback());
        assert_eq!(gemma.passage_mode, "embeddinggemma_passage");
        assert_eq!(gemma.query_mode, "embeddinggemma_query");
        assert!(gemma.requires_reindex(&hash));
        assert!(gemma.is_compatible_with(&gemma));
        assert!(gemma
            .query_vector_mismatch(" huggingface:google/embeddinggemma-2:768 ", 768)
            .is_none());
        let reason = gemma
            .query_vector_mismatch("lattice-local-hash-v1:384", 384)
            .expect("hash query against a gemma index is a mismatch");
        assert!(
            reason.contains("384d") && reason.contains("768d"),
            "{reason}"
        );
        assert!(gemma
            .query_vector_mismatch("huggingface:google/embeddinggemma-2:768", 512)
            .is_some());
    }
}
