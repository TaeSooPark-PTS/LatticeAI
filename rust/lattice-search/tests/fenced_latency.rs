use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_search::hnsw::{query_fenced, FenceState};
use lattice_search::service::{
    graph_search, keyword_search_ranked, vector_search, GraphSearchOptions, Scope,
};
use lattice_search::service_hybrid::{service_hybrid_search, ServiceHybridOptions};

const DIM: usize = 384;
const SAMPLES: usize = 40;
const CHUNKS_PER_DOC: usize = 20;

fn p95(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[(samples.len() * 95).div_ceil(100) - 1]
}

fn text(n: usize) -> String {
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
                .prepare("INSERT INTO nodes VALUES(?1,'Document',?2,?2,'{}','{}','2026','2026')")?;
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
                    format!("doc{}", n / CHUNKS_PER_DOC),
                );
                if n % CHUNKS_PER_DOC == 0 {
                    node.execute([&doc, &text])?;
                    typed.execute([&doc, &text])?;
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
    let rows = std::env::var("LATTICE_FENCE_ROWS")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(100_000);
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
    let writer = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
    let model = LocalEmbeddingModel::new(DIM);
    for from in (0..rows).step_by(10_000) {
        add(&writer, &model, from, (from + 10_000).min(rows));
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
    let current = p95((0..SAMPLES).map(|n| settled(&text(n * 97))).collect());
    let mut merged = Vec::new();
    for round in 0..SAMPLES {
        let from = rows + round * 500;
        add(&writer, &model, from, from + 500);
        let (elapsed, found) = fenced(&text(from + 3));
        let found = found.unwrap();
        assert!(found.ids.contains(&format!("c{}", from + 3)), "{round}");
        assert_eq!(found.state, FenceState::Merged { rows: 500 });
        merged.push(elapsed);
        settled("orbital");
    }
    println!(
        "fenced p95: current {current:?}, merging 500 rows {:?}",
        p95(merged)
    );

    let scope = Scope::for_workspace("w1");
    let options = ServiceHybridOptions {
        scope: scope.clone(),
        ..Default::default()
    };
    let read_write = rusqlite::Connection::open(dir.path().join("graph.sqlite")).unwrap();
    let measure = |name: &str, run: &dyn Fn(&str)| {
        run("warm up");
        let samples = (0..SAMPLES)
            .map(|n| {
                let query = text(n * 131);
                let started = Instant::now();
                run(&query);
                started.elapsed()
            })
            .collect();
        println!("{name} p95: {:?}", p95(samples));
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
