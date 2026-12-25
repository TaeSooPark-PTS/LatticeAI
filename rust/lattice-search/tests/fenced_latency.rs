use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_search::graph_reads::{relationship_search, RelationshipQuery};
use lattice_search::hnsw::{query_fenced, FenceState};
use lattice_search::service::{
    graph_search, keyword_search_ranked, vector_search, GraphSearchOptions, Scope,
};
use lattice_search::service_hybrid::{service_hybrid_search, ServiceHybridOptions};
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use lattice_vault::Vault;

const DIM: usize = 384;
const SAMPLES: usize = 40;

fn p95(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[(samples.len() * 95).div_ceil(100) - 1]
}

fn report(name: &str, mut samples: Vec<Duration>) {
    samples.sort();
    let middle = samples[samples.len() / 2];
    println!("{name} p50: {middle:?}, p95: {:?}", p95(samples));
}

fn setting(name: &str, otherwise: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(otherwise)
}

/// How many chunks one document has. Fewer of them make more documents to look words up in.
fn chunks_per_doc() -> usize {
    setting("LATTICE_FENCE_PER_DOC", 20)
}

/// Whether the store holds long passages and a graph of concepts instead of three-word chunks.
fn prose() -> bool {
    std::env::var_os("LATTICE_FENCE_PROSE").is_some()
}

/// Words of a made-up language in which, as in a real one, a few words come up all the time.
fn passage(seed: usize, words: usize) -> String {
    const HEAD: [&str; 16] = [
        "bra", "tel", "mor", "kin", "sal", "ven", "pro", "dic", "lun", "gar", "회의", "예산",
        "계약", "검색", "보고", "일정",
    ];
    const TAIL: [&str; 16] = [
        "ta", "ron", "vis", "mel", "dor", "kes", "lin", "pha", "gis", "nor", "자료", "담당",
        "결정", "초안", "계획", "정리",
    ];
    let mut state = (seed as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1_u64 << 53) as f64
    };
    let words: Vec<String> = (0..words)
        .map(|_| {
            let rank = (20_000_f64.powf(next()) - 1.0) as usize;
            let (a, b, c) = (rank % 16, rank / 16 % 16, rank / 256);
            if c == 0 {
                format!("{}{}", HEAD[a], TAIL[b])
            } else {
                format!("{}{}{}", HEAD[a], TAIL[b], HEAD[c % 10]) + TAIL[c / 10 % 10]
            }
        })
        .collect();
    words.join(" ")
}

fn question(n: usize) -> String {
    if prose() {
        passage(n * 97 + 5_000_003, 3 + n % 5)
    } else {
        text(n)
    }
}

const CONCEPTS: usize = 4_000;

/// Concepts that the documents mention, a few of them in very many documents.
fn add_concepts(writer: &GraphWriter, docs: usize) {
    let spec = |id: String, title: String| NodeSpec {
        id,
        node_type: "Concept".into(),
        title,
        workspace_id: Some("w1".into()),
        ..NodeSpec::default()
    };
    let nodes: Vec<NodeSpec> = (0..CONCEPTS)
        .map(|n| spec(format!("concept{n}"), passage(n + 9_000_000, 2)))
        .collect();
    writer.upsert_nodes(&nodes).unwrap();
    let edges: Vec<EdgeSpec> = (0..docs)
        .flat_map(|doc| {
            (0..8_usize).map(move |slot| {
                let spread = ((doc * 8 + slot) * 7_919 % 10_007) as f64 / 10_007.0;
                EdgeSpec {
                    from_node: format!("doc{doc}"),
                    to_node: format!("concept{}", (CONCEPTS as f64).powf(spread) as usize - 1),
                    edge_type: "mentions".into(),
                    weight: 1.0,
                    metadata: serde_json::Map::new(),
                    legacy_label: None,
                }
            })
        })
        .collect();
    for part in edges.chunks(5_000) {
        writer.upsert_edges(part).unwrap();
    }
}

fn text(n: usize) -> String {
    if prose() {
        return passage(n, 90) + &format!(" item{n}");
    }
    const WORDS: [&str; 12] = [
        "orbital", "drift", "budget", "meeting", "garden", "invoice", "kernel", "recipe",
        "contract", "antenna", "holiday", "ledger",
    ];
    let pick = |salt: usize| WORDS[(n * 7 + salt * 31 + n / 11) % WORDS.len()];
    format!("{} {} {} item{n}", pick(1), pick(2), pick(3))
}

fn add(writer: &GraphWriter, model: &LocalEmbeddingModel, from: usize, to: usize) {
    writer
        .write_txn(|conn| {
            let mut chunk = conn.prepare("INSERT INTO chunks VALUES (?1, ?3, ?2, '{}', '2026')")?;
            let mut node = conn
                .prepare("INSERT INTO nodes VALUES(?1,'Document',?3,?2,'{}','{}','2026','2026')")?;
            let mut typed = conn.prepare(
                "INSERT OR REPLACE INTO nodes_v2(id,type,label,workspace_id,created_at,updated_at)
                 VALUES(?1,'Document',?2,'w1','2026','2026')",
            )?;
            let mut vector = conn.prepare(
                "INSERT INTO vector_embeddings VALUES (?1,'chunk',?6,?1,?2,?3,?4,'{}',?5)",
            )?;
            for n in from..to {
                let (id, text, doc) = (
                    format!("c{n}"),
                    text(n),
                    format!("doc{}", n / chunks_per_doc()),
                );
                if n % chunks_per_doc() == 0 {
                    let title: String = text.chars().take(48).collect();
                    node.execute([&doc, &text, &title])?;
                    typed.execute([&doc, &title])?;
                }
                chunk.execute([&id, &text, &doc])?;
                vector.execute(rusqlite::params![
                    id,
                    model.encode(&model.embed(&text)),
                    DIM as i64,
                    model.model_id(),
                    format!("{to:09}"),
                    doc
                ])?;
            }
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "builds a 100,000-chunk index; run with --release --ignored --nocapture"]
fn a_hundred_thousand_chunks_answer_while_the_index_lags() {
    let rows = setting("LATTICE_FENCE_ROWS", 100_000);
    let own = tempfile::tempdir().unwrap();
    let kept = std::env::var_os("LATTICE_FENCE_DIR").map(std::path::PathBuf::from);
    let dir = kept.as_deref().unwrap_or(own.path());
    std::fs::create_dir_all(dir).unwrap();
    let ready = dir.join("ready").exists();
    if std::env::var_os("LATTICE_FENCE_SEALED").is_some() {
        std::env::set_var(lattice_vault::device::KEYSTORE_ENV, "software");
        let vault = if ready {
            Vault::open_on_device(dir).unwrap()
        } else {
            Vault::create(dir, "2026-01-01T00:00:00Z").unwrap().vault
        };
        lattice_vault::registry::publish(&Arc::new(vault));
    }
    let store = Arc::new(Store::open(&dir.join("graph.sqlite")).unwrap());
    let writer = GraphWriter::open(Arc::clone(&store), dir.join("blobs")).unwrap();
    let model = LocalEmbeddingModel::new(DIM);
    if !ready {
        for from in (0..rows).step_by(10_000) {
            add(&writer, &model, from, (from + 10_000).min(rows));
        }
        if prose() {
            add_concepts(&writer, rows / chunks_per_doc());
        }
    }
    let fenced = |query: &str| {
        store
            .with_read_conn(|conn| {
                let vector = model.embed(query);
                let started = Instant::now();
                let found = query_fenced(conn, model.model_id(), DIM, &vector, 30, "w1");
                Ok((started.elapsed(), found))
            })
            .unwrap()
    };
    let building = Instant::now();
    while fenced("orbital drift").1.is_err() {
        std::thread::sleep(Duration::from_millis(200));
        assert!(building.elapsed() < Duration::from_secs(600), "index build");
    }
    println!("index of {rows} built in {:.1?}", building.elapsed());

    let settled = |query: &str| loop {
        let (elapsed, found) = fenced(query);
        if found.is_ok_and(|found| found.state == FenceState::Current) {
            return elapsed;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let current = p95((0..SAMPLES).map(|n| settled(&question(n * 97))).collect());
    let mut merged = Vec::new();
    for round in 0..if ready { 0 } else { SAMPLES } {
        let from = rows + round * 500;
        add(&writer, &model, from, from + 500);
        let (elapsed, found) = fenced(&text(from + 3));
        let found = found.unwrap();
        assert!(found.ids.contains(&format!("c{}", from + 3)), "{round}");
        assert_eq!(found.state, FenceState::Merged { rows: 500 });
        merged.push(elapsed);
        settled("orbital");
    }
    println!("fenced p95: current {current:?}");
    if !merged.is_empty() {
        println!("merging 500 rows p95: {:?}", p95(merged));
    }
    std::fs::write(dir.join("ready"), "").unwrap();

    let scope = Scope::for_workspace("w1");
    let options = ServiceHybridOptions {
        scope: scope.clone(),
        ..Default::default()
    };
    let read_write = lattice_base::store::open_read_write(&dir.join("graph.sqlite")).unwrap();
    let measure = |name: &str, run: &dyn Fn(&str)| {
        run("warm up");
        let samples: Vec<Duration> = (0..SAMPLES)
            .map(|n| {
                let query = question(n * 131);
                let started = Instant::now();
                run(&query);
                started.elapsed()
            })
            .collect();
        report(name, samples);
    };
    let read = |run: &dyn Fn(&rusqlite::Connection)| {
        store
            .with_read_conn(|conn| {
                run(conn);
                Ok(())
            })
            .unwrap();
    };
    measure("vector", &|query| {
        read(&|conn| {
            vector_search(
                conn,
                &model,
                query,
                options.vector_limit,
                0.0,
                &scope,
                false,
            )
            .unwrap();
        });
    });
    measure("keyword", &|query| {
        read(&|conn| {
            keyword_search_ranked(
                conn,
                query,
                options.keyword_limit,
                &scope,
                options.keyword_ranking,
            )
            .unwrap();
        });
    });
    measure("relationships", &|query| {
        read(&|conn| {
            let request = RelationshipQuery {
                query: query.to_string(),
                limit: options.graph_limit,
                allowed_workspaces: scope.allowed_workspaces.clone(),
                ..RelationshipQuery::default()
            };
            relationship_search(conn, &request).unwrap();
        });
    });
    measure("graph", &|query| {
        read(&|conn| {
            let options = GraphSearchOptions {
                limit: options.graph_limit,
                expand_depth: 1,
                scope: scope.clone(),
                keyword_ranking: options.keyword_ranking,
            };
            graph_search(conn, query, &options).unwrap();
        });
    });
    measure("hybrid, one reader", &|query| {
        service_hybrid_search(&read_write, &model, query, &options).unwrap();
    });
    measure("hybrid, three readers", &|query| {
        read(&|conn| {
            service_hybrid_search(conn, &model, query, &options).unwrap();
        });
    });
}
