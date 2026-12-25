//! What the vector index writes while a store grows, and what it finds afterwards.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_search::hnsw::{cache_stats, flush_dirty, query_fenced};
use lattice_search::service::{vector_search, Scope};

const DIM: usize = 64;
const FIRST: usize = 900;
const LATER: usize = 600;
/// Scores this close are the same score, rounded differently.
const TIE: f64 = 1e-6;
const PAGE: usize = 4_096;
const SMALL: &str = "small";

struct Brain {
    dir: tempfile::TempDir,
    store: Arc<Store>,
    writer: GraphWriter,
    model: LocalEmbeddingModel,
}

fn text(n: usize) -> String {
    const WORDS: [&str; 14] = [
        "예산",
        "회의",
        "정원",
        "계약",
        "안테나",
        "휴가",
        "장부",
        "orbital",
        "drift",
        "kernel",
        "recipe",
        "invoice",
        "garden",
        "ledger",
    ];
    let word = |salt: usize| WORDS[(n * salt + n / (salt + 2)) % WORDS.len()];
    format!("{} {} {} {} 항목{n}", word(3), word(5), word(11), word(17))
}

fn workspace(n: usize) -> &'static str {
    if n.is_multiple_of(40) {
        SMALL
    } else {
        "large"
    }
}

impl Brain {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
        let writer = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
        Self {
            dir,
            store,
            writer,
            model: LocalEmbeddingModel::new(DIM),
        }
    }

    fn add(&self, from: usize, to: usize) {
        self.writer
            .write_txn(|conn| {
                for n in from..to {
                    let (id, doc, text) = (format!("c{n}"), format!("d{n}"), text(n));
                    conn.execute(
                        "INSERT INTO nodes VALUES(?1,'Document',?2,?2,'{}','{}','2026','2026')",
                        [&doc, &text],
                    )?;
                    conn.execute(
                        "INSERT OR REPLACE INTO nodes_v2(id,type,label,workspace_id,created_at,
                             updated_at) VALUES(?1,'Document',?2,?3,'2026','2026')",
                        [doc.as_str(), &text, workspace(n)],
                    )?;
                    conn.execute(
                        "INSERT INTO chunks VALUES (?1, ?3, ?2, '{}', '2026')",
                        [&id, &text, &doc],
                    )?;
                    conn.execute(
                        "INSERT INTO vector_embeddings VALUES (?1,'chunk',?6,?1,?2,?3,?4,'{}',?5)",
                        rusqlite::params![
                            id,
                            self.model.encode(&self.model.embed(&text)),
                            DIM as i64,
                            self.model.model_id(),
                            format!("{to:09}"),
                            doc
                        ],
                    )?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn nearest(&self, query: &str, k: usize) -> Vec<String> {
        let vector = self.model.embed(query);
        self.store
            .with_read_conn(|conn| {
                Ok(query_fenced(
                    conn,
                    self.model.model_id(),
                    DIM,
                    &vector,
                    k,
                    "*",
                ))
            })
            .unwrap()
            .unwrap()
            .ids
    }

    fn score(&self, query: &str, n: usize) -> f64 {
        let (query, stored) = (self.model.embed(query), self.model.embed(&text(n)));
        query.iter().zip(&stored).map(|(a, b)| a * b).sum()
    }

    /// The lowest score among the `k` best of the given items, found by scoring them all.
    fn exact_floor(&self, query: &str, k: usize, among: impl Iterator<Item = usize>) -> f64 {
        let mut scores: Vec<f64> = among.map(|n| self.score(query, n)).collect();
        scores.sort_by(|a, b| b.total_cmp(a));
        scores.truncate(k);
        scores.last().copied().unwrap_or(f64::MAX) - TIE
    }

    fn files(&self) -> HashMap<PathBuf, Vec<u8>> {
        std::fs::read_dir(self.dir.path().join("ann"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| (entry.path(), std::fs::read(entry.path()).unwrap()))
            .collect()
    }
}

/// The bytes that went to disk between two states: pages of the index, and its description whole.
fn written(before: &HashMap<PathBuf, Vec<u8>>, after: &HashMap<PathBuf, Vec<u8>>) -> usize {
    let paged = |path: &Path| path.extension().is_some_and(|kind| kind == "v2");
    after
        .iter()
        .map(|(path, now)| match before.get(path) {
            Some(old) if old == now => 0,
            Some(old) if paged(path) => {
                let old: Vec<&[u8]> = old.chunks(PAGE).collect();
                now.chunks(PAGE)
                    .enumerate()
                    .filter(|(at, page)| old.get(*at) != Some(page))
                    .map(|(_, page)| page.len())
                    .sum()
            }
            _ => now.len(),
        })
        .sum()
}

fn number(id: &str) -> usize {
    id[1..].parse().unwrap()
}

fn recall(brain: &Brain, live: &dyn Fn(usize) -> bool) -> f64 {
    const K: usize = 10;
    let queries: Vec<usize> = (0..60).map(|n| n * 23 + 1).collect();
    let found: usize = queries
        .iter()
        .map(|n| {
            let query = text(*n);
            let floor = brain.exact_floor(&query, K, (0..FIRST + LATER).filter(|n| live(*n)));
            let near = brain.nearest(&query, K);
            assert_eq!(near.iter().collect::<HashSet<_>>().len(), K);
            near.iter()
                .map(|id| number(id))
                .filter(|n| live(*n) && brain.score(&query, *n) >= floor)
                .count()
        })
        .sum();
    found as f64 / (queries.len() * K) as f64
}

#[test]
fn a_growing_store_rarely_writes_its_index_and_still_finds_everything() {
    let brain = Brain::new();
    brain.add(0, FIRST);
    brain.nearest("예산 회의", 10);
    flush_dirty();
    let first = brain.files();
    let saves = cache_stats().snapshot_saves;

    let mut whole_index_each_time = 0;
    let mut on_disk = first.clone();
    let mut bytes = 0;
    for n in FIRST..FIRST + LATER {
        brain.add(n, n + 1);
        assert!(brain.nearest(&text(n), 5).contains(&format!("c{n}")));
        whole_index_each_time += first.values().map(Vec::len).sum::<usize>();
        if n % 32 == 0 || n + 1 == FIRST + LATER {
            let now = brain.files();
            bytes += written(&on_disk, &now);
            on_disk = now;
        }
    }
    assert_eq!(
        cache_stats().snapshot_saves - saves,
        1,
        "one save at 512 changes"
    );
    let kept_in_the_store: i64 = brain
        .store
        .with_read_conn(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM hnsw_snapshots", [], |row| row.get(0))?)
        })
        .unwrap();
    assert_eq!(kept_in_the_store, 0);
    let factor = whole_index_each_time as f64 / bytes as f64;
    println!("{LATER} commits wrote {bytes} bytes of index, {factor:.0} times less");
    assert!(factor >= 300.0, "{factor}");

    let grown = recall(&brain, &|_| true);
    let gone = |n: usize| n % 4 == 1;
    brain
        .writer
        .write_txn(|conn| {
            for n in (0..FIRST + LATER).filter(|n| gone(*n)) {
                conn.execute(
                    "DELETE FROM vector_embeddings WHERE item_id = ?1",
                    [format!("c{n}")],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let thinned = recall(&brain, &|n| !gone(n));
    flush_dirty();
    let compacted = recall(&brain, &|n| !gone(n));
    println!(
        "recall@10: grown {grown:.3}, a quarter deleted {thinned:.3}, compacted {compacted:.3}"
    );
    for share in [grown, thinned, compacted] {
        assert!(share >= 0.99, "{share}");
    }
}

#[test]
fn a_small_workspace_finds_its_own_items_in_a_large_store() {
    let brain = Brain::new();
    brain.add(0, FIRST + LATER);
    let scope = Scope::for_workspace(SMALL);
    let own: Vec<usize> = (0..FIRST + LATER)
        .filter(|n| workspace(*n) == SMALL)
        .collect();
    let mut found = 0;
    let mut expected = 0;
    for n in (0..FIRST + LATER).step_by(47) {
        let query = text(n);
        let report = brain
            .store
            .with_read_conn(|conn| {
                vector_search(conn, &brain.model, &query, 10, -1.0, &scope, false)
            })
            .unwrap();
        let floor = brain.exact_floor(&query, 10, own.iter().copied());
        let hits: Vec<usize> = report["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|hit| hit["source_node"].as_str().or(hit["id"].as_str()))
            .map(number)
            .collect();
        assert!(hits.iter().all(|n| workspace(*n) == SMALL), "{hits:?}");
        expected += 10;
        found += hits
            .iter()
            .filter(|n| brain.score(&query, **n) >= floor)
            .count();
    }
    let share = found as f64 / expected as f64;
    println!("recall@10 within the small workspace: {share:.3}");
    assert!(share >= 0.99, "{share}");
}
