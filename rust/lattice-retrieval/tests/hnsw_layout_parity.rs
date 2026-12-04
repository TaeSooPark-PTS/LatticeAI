use std::collections::HashSet;

use lattice_retrieval::native_hnsw::{decode_snapshot, encode_snapshot, NativeHnswGraph};
use sha2::{Digest, Sha256};

const ENCODED_SHA256: &str = "74a98ef29c228bfdaa2c42f6789ed92f41208a0e24d4edec14babed30358033c";
const QUERIES_SHA256: &str = "1fdcdcc7d9fa472c86b9ea9d0d0395baa26812e97d2032d3d0b36e0c79c5049c";

struct Lcg(u64);

impl Lcg {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }

    fn row(&mut self, dim: usize) -> Vec<f32> {
        (0..dim).map(|_| self.unit()).collect()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn churned_graph(dim: usize) -> NativeHnswGraph {
    let mut rng = Lcg(11);
    let mut graph = NativeHnswGraph::new(dim);
    for i in 0..1_200 {
        graph.upsert(format!("doc-{i}"), format!("h{i}"), &rng.row(dim));
    }
    for i in (0..1_200).step_by(7) {
        graph.upsert(format!("doc-{i}"), format!("h{i}-v2"), &rng.row(dim));
    }
    for i in (0..1_200).step_by(5) {
        graph.upsert(format!("doc-{i}"), format!("h{i}"), &rng.row(dim));
    }
    let present: HashSet<String> = (0..1_200)
        .filter(|i| i % 9 != 0)
        .map(|i| format!("doc-{i}"))
        .collect();
    graph.remove_missing(&present);
    for i in 1_200..1_500 {
        graph.upsert(format!("doc-{i}"), format!("h{i}"), &rng.row(dim));
    }
    graph
}

fn query_digest(graph: &NativeHnswGraph, dim: usize) -> String {
    let mut rng = Lcg(23);
    let mut hasher = Sha256::new();
    for _ in 0..64 {
        let query: Vec<f64> = rng.row(dim).into_iter().map(f64::from).collect();
        for (id, score) in graph.query_scored(&query, 12) {
            hasher.update(id.as_bytes());
            hasher.update(score.to_le_bytes());
        }
    }
    hex(&hasher.finalize())
}

#[test]
fn layout_change_keeps_snapshot_bytes_and_query_results_identical() {
    let dim = 48;
    let graph = churned_graph(dim);
    let encoded = encode_snapshot(&graph);
    let encoded_digest = hex(&Sha256::digest(&encoded));
    let queries = query_digest(&graph, dim);
    assert_eq!((graph.slot_count(), graph.active_len()), (1_912, 1_366));
    assert_eq!(encoded_digest, ENCODED_SHA256);
    assert_eq!(queries, QUERIES_SHA256);
    let compacted = graph.compacted();
    let restored = decode_snapshot(&encode_snapshot(&compacted)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(query_digest(&restored, dim), query_digest(&compacted, dim));
    assert_eq!(encode_snapshot(&restored), encode_snapshot(&compacted));
}
