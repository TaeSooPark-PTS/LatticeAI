use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

use lattice_auth::{AuthConfig, AuthState};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_knowledge::graph_write::types::IngestContentRequest;
use lattice_knowledge::graph_write::GraphWriter;
use lattice_search::communities::{
    communities_for, compute, hierarchy, leiden, load_input, load_persisted, modularity,
    persist_communities, WeightedGraph,
};
use lattice_search::state::shared::BrainState;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

const ALICE: &str = "alice@leiden.test";
const BOB: &str = "bob@leiden.test";

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

fn planted(
    groups: usize,
    size: usize,
    p_in: f64,
    p_out: f64,
    seed: u64,
) -> Vec<(usize, usize, f64)> {
    let mut rng = Rng(seed);
    let n = groups * size;
    let mut edges = Vec::new();
    for a in 0..n {
        for b in (a + 1)..n {
            let p = if a / size == b / size { p_in } else { p_out };
            if rng.chance(p) {
                edges.push((a, b, 1.0));
            }
        }
    }
    edges
}

fn purity(assignment: &[usize], size: usize) -> f64 {
    let groups = assignment.len() / size;
    let mut agree = 0usize;
    for g in 0..groups {
        let mut counts: HashMap<usize, usize> = HashMap::new();
        for label in &assignment[g * size..(g + 1) * size] {
            *counts.entry(*label).or_insert(0) += 1;
        }
        agree += counts.values().copied().max().unwrap_or(0);
    }
    agree as f64 / assignment.len() as f64
}

#[test]
fn planted_partitions_are_recovered_with_high_modularity_and_deterministically() {
    let edges = planted(10, 30, 0.35, 0.004, 11);
    let graph = WeightedGraph::from_edges(300, &edges);
    let assignment = leiden(&graph, 1.0);
    let q = modularity(&graph, &assignment, 1.0);
    assert!(
        purity(&assignment, 30) >= 0.97,
        "purity {}",
        purity(&assignment, 30)
    );
    assert!(q >= 0.75, "modularity {q}");
    let mut reversed = edges.clone();
    reversed.reverse();
    assert_eq!(
        leiden(&WeightedGraph::from_edges(300, &reversed), 1.0),
        assignment
    );
    let levels = hierarchy(&graph);
    assert_eq!(levels.len(), 3);
    assert_eq!(levels[0].assignment, assignment);
    assert!(levels[2].community_count <= levels[1].community_count);
    assert!(levels[1].community_count <= levels[0].community_count);
    for pair in levels.windows(2) {
        for (a, b) in pair[0].assignment.iter().zip(&pair[1].assignment) {
            let siblings: BTreeSet<usize> = pair[0]
                .assignment
                .iter()
                .zip(&pair[1].assignment)
                .filter(|(fine, _)| *fine == a)
                .map(|(_, coarse)| *coarse)
                .collect();
            assert_eq!(siblings, BTreeSet::from([*b]));
        }
    }
}

#[test]
fn ten_thousand_nodes_partition_within_budget() {
    let n = 10_000;
    let size = 50;
    let mut rng = Rng(5);
    let mut edges = Vec::new();
    for a in 0..n {
        for _ in 0..4 {
            let b = (a / size) * size + (rng.next() % size as u64) as usize;
            if a != b {
                edges.push((a, b, 1.0));
            }
        }
        if rng.chance(0.2) {
            edges.push((a, (rng.next() % n as u64) as usize, 1.0));
        }
    }
    let graph = WeightedGraph::from_edges(n, &edges);
    let started = Instant::now();
    let levels = hierarchy(&graph);
    let elapsed = started.elapsed();
    println!(
        "10k-node Leiden hierarchy: {elapsed:?}, counts {:?}, modularity {:.4}",
        levels.iter().map(|l| l.community_count).collect::<Vec<_>>(),
        levels[0].modularity
    );
    assert!(levels[0].modularity > 0.7);
    assert!(elapsed.as_secs_f64() < 20.0, "debug build took {elapsed:?}");
}

struct Brain {
    dir: tempfile::TempDir,
    store: Arc<Store>,
    graph: GraphWriter,
}

impl Brain {
    fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("kg.sqlite")).unwrap());
        let graph = GraphWriter::open(store.clone(), dir.path().join("blobs")).unwrap();
        Self { dir, store, graph }
    }

    fn note(&self, title: &str, owner: &str, visibility: &str) -> String {
        self.graph
            .ingest_content(&IngestContentRequest {
                source_type: "note".into(),
                title: title.into(),
                text: format!("{title} body text"),
                owner: Some(owner.into()),
                workspace_id: Some("personal".into()),
                visibility: Some(visibility.into()),
                ..Default::default()
            })
            .unwrap()
            .node_id
    }

    fn link(&self, a: &str, b: &str) {
        self.store
            .with_write_txn(|txn| {
                let id = format!("e-{a}-{b}");
                txn.execute(
                    "INSERT INTO edges (id, from_node, to_node, type, weight, metadata_json, created_at) VALUES (?1, ?2, ?3, 'RELATES_TO', 1.0, '{}', '2026-01-01')",
                    rusqlite::params![id, a, b],
                )?;
                txn.execute(
                    "INSERT INTO edges_v2 (id, source, target, type, weight, metadata, created_at) VALUES (?1, ?2, ?3, 'RELATES_TO', 1.0, '{}', '2026-01-01')",
                    rusqlite::params![id, a, b],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn seeded() -> (Self, Vec<String>, String) {
        let brain = Self::open();
        let shared: Vec<String> = (0..6)
            .map(|i| brain.note(&format!("Shared roadmap {i}"), ALICE, "workspace"))
            .collect();
        for a in 0..shared.len() {
            for b in (a + 1)..shared.len() {
                brain.link(&shared[a], &shared[b]);
            }
        }
        let secret = brain.note("Alice obsidianfalcon diary", ALICE, "private");
        brain.link(&secret, &shared[0]);
        brain.link(&secret, &shared[1]);
        (brain, shared, secret)
    }
}

fn mentions(value: &impl serde::Serialize, needle: &str) -> bool {
    serde_json::to_string(value).unwrap().contains(needle)
}

#[test]
fn private_documents_never_reach_the_shared_or_a_peer_view() {
    let (brain, shared, secret) = Brain::seeded();
    let conn = lattice_base::store::open_read_only(brain.store.path()).unwrap();
    let shared_view = load_input(&conn, "personal", None).unwrap();
    assert!(shared_view.shared_only);
    assert!(shared_view.nodes.iter().all(|n| n.id != secret));
    assert!(shared
        .iter()
        .all(|id| shared_view.nodes.iter().any(|n| &n.id == id)));
    let bob = load_input(&conn, "personal", Some(BOB)).unwrap();
    assert!(bob.nodes.iter().all(|n| n.id != secret));
    let alice = load_input(&conn, "personal", Some(ALICE)).unwrap();
    assert!(!alice.shared_only);
    assert!(alice.nodes.iter().any(|n| n.id == secret));

    let shared_result = compute(shared_view, "t0".into());
    assert!(!mentions(&shared_result.summaries, &secret));
    assert!(!mentions(&shared_result.summaries, "obsidianfalcon"));
    let alice_result = compute(alice, "t0".into());
    assert!(mentions(&alice_result.summaries, &secret));

    brain
        .store
        .with_write_txn(|txn| {
            let refused = persist_communities(txn, &alice_result)?;
            assert!(!refused.persisted);
            let stored = persist_communities(txn, &shared_result)?;
            assert!(stored.persisted);
            assert_eq!(stored.rows, shared_result.summaries.len());
            Ok(())
        })
        .unwrap();
    let rows = load_persisted(&conn, "personal").unwrap();
    assert_eq!(rows.len(), shared_result.summaries.len());
    assert!(rows.iter().all(|row| !row.member_ids.contains(&secret)));
    assert!(rows.iter().all(|row| !row.title.contains("obsidianfalcon")));
    assert_eq!(
        rows.iter().map(|r| r.level).collect::<BTreeSet<_>>(),
        BTreeSet::from([0, 1, 2])
    );
    let (cached, fresh) =
        communities_for(&conn, "personal", Some(BOB), false, || "t1".into()).unwrap();
    assert!(fresh);
    let (again, fresh_again) =
        communities_for(&conn, "personal", Some(BOB), false, || "t2".into()).unwrap();
    assert!(!fresh_again);
    assert!(Arc::ptr_eq(&cached, &again));
    drop(brain.dir);
}

async fn serve(brain: &Brain) -> (String, String, String, tokio::task::JoinHandle<()>) {
    let env = HashMap::from([("LATTICEAI_REQUIRE_AUTH".into(), "1".into())]);
    let mut config = AuthConfig::from_map(&env, None);
    config.data_dir = brain.dir.path().to_owned();
    let auth = AuthState::new(config);
    let mut users = lattice_auth::Users::new();
    for email in [ALICE, BOB] {
        let row = json!({"email": email, "id": lattice_auth::stable_user_id(email), "role": "user", "disabled": false});
        users.insert(email, row.as_object().unwrap().clone());
    }
    auth.users().save(&users);
    let alice = auth
        .sessions()
        .create(&lattice_auth::stable_user_id(ALICE), Some(ALICE));
    let bob = auth
        .sessions()
        .create(&lattice_auth::stable_user_id(BOB), Some(BOB));
    let runtime = RuntimeConfig::resolve(brain.dir.path().to_str(), None, None, None);
    let state = BrainState::new(auth, runtime, brain.store.clone()).with_graph(brain.graph.clone());
    let router = lattice_retrieval::brain_api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (origin, alice, bob, server)
}

async fn get(origin: &str, token: &str, path: &str) -> (StatusCode, Value) {
    let response = Client::new()
        .get(format!("{origin}{path}"))
        .bearer_auth(token)
        .header("x-workspace-id", "personal")
        .send()
        .await
        .unwrap();
    let status = response.status();
    (
        status,
        serde_json::from_str(&response.text().await.unwrap()).unwrap(),
    )
}

#[tokio::test]
async fn communities_and_clusters_endpoints_serve_the_leiden_hierarchy() {
    let (brain, shared, secret) = Brain::seeded();
    let (origin, alice, bob, server) = serve(&brain).await;
    let (status, body) = get(&origin, &bob, "/api/brain/communities?level=0&limit=64").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["algorithm"], "leiden");
    assert_eq!(body["level"], 0);
    assert!(body["node_count"].as_u64().unwrap() >= shared.len() as u64);
    for key in ["modularity", "level_counts", "computed_at", "communities"] {
        assert!(body.get(key).is_some(), "missing {key}: {body}");
    }
    assert!(!body.to_string().contains(&secret));
    assert_eq!(body["persisted"]["persisted"], true, "{body}");
    let (_, mine) = get(&origin, &alice, "/api/brain/communities?recompute=true").await;
    assert!(mine.to_string().contains(&secret));
    assert_eq!(mine["persisted"]["persisted"], false);
    let (status, bad) = get(&origin, &bob, "/api/brain/communities?level=7").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    let (status, clusters) = get(&origin, &bob, "/api/brain/clusters").await;
    assert_eq!(status, StatusCode::OK, "{clusters}");
    assert_eq!(clusters["algorithm"], "leiden");
    let first = &clusters["clusters"][0];
    assert!(first["size"].as_u64().unwrap() >= 2);
    assert!(first["members"][0]["id"].is_string());
    assert!(!clusters.to_string().contains(&secret));
    server.abort();
}
