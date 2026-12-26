//! Background upkeep: indexes, the write-ahead log and the reading of the system state.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lattice_base::resource::tasks::{spawn_service, TaskRegistry};
use lattice_base::resource::{grid_wait, EcoScheduler, WorkClass};
use lattice_base::store::maintenance::Demand;
use lattice_base::store::{CoreError, Store};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::node_terms;
use lattice_retrieval::answer_cache::AnswerCache;
use lattice_search::communities::{persist_communities, recompute_drifted};
use lattice_search::hnsw::upkeep::{discard_stored_snapshots, holds_stored_snapshots};
use lattice_search::state::shared::now_iso;
use tokio::task::JoinHandle;

use super::kept_prompts::KeptPrompts;

const CHECK: Duration = Duration::from_secs(30);
const SLICE_REST: Duration = Duration::from_millis(200);

/// When a pass over the indexes is due.
#[derive(Debug, Clone, Copy)]
struct Schedule {
    check: Duration,
    /// Shortest time between two passes while the machine is quiet.
    quiet: Duration,
    /// Longest time without a pass, however busy the machine is.
    latest: Duration,
}

const SCHEDULE: Schedule = Schedule {
    check: CHECK,
    quiet: Duration::from_secs(600),
    latest: Duration::from_secs(3_600),
};

impl Schedule {
    fn due(self, since_last: Duration, window: bool) -> bool {
        since_last >= self.latest || (window && since_last >= self.quiet)
    }
}

/// The upkeep tasks of one running gateway.
pub(super) struct Upkeep {
    tasks: Vec<JoinHandle<()>>,
}

impl Upkeep {
    pub(super) fn start(
        graph: Option<GraphWriter>,
        answers: Option<Arc<AnswerCache>>,
        prompts: Option<KeptPrompts>,
    ) -> Self {
        EcoScheduler::process().follow_system();
        let mut tasks = vec![spawn_service(
            "host.system_state",
            WorkClass::Maintenance,
            follow_state(),
        )];
        if let Some(graph) = &graph {
            tasks.push(spawn_service(
                "host.store_maintenance",
                WorkClass::Maintenance,
                checkpoints(Arc::clone(graph.store())),
            ));
        }
        tasks.push(spawn_service(
            "host.index_maintenance",
            WorkClass::Maintenance,
            indexes(graph, answers, prompts, SCHEDULE),
        ));
        Self { tasks }
    }

    /// Ends the tasks and hands the checkpoints back to the writers.
    pub(super) async fn stop(self) {
        for task in &self.tasks {
            task.abort();
        }
        for task in self.tasks {
            let _ = task.await;
        }
    }
}

/// Reads the system state again on every shared tick, for changes that came without a notice.
async fn follow_state() {
    loop {
        grid_wait(CHECK).await;
        let _ = tokio::task::spawn_blocking(|| EcoScheduler::process().refresh()).await;
    }
}

/// Checkpoints of one store, taken over from its writers until this is dropped.
struct Checkpoints(Arc<Store>);

impl Drop for Checkpoints {
    fn drop(&mut self) {
        self.0.release_checkpoints();
    }
}

fn demand(registry: &TaskRegistry) -> Demand {
    if registry.quiet_for().is_zero() {
        Demand::Interactive
    } else if registry.works_quietly() {
        Demand::Background
    } else {
        Demand::Idle
    }
}

async fn checkpoints(store: Arc<Store>) {
    store.take_over_checkpoints();
    let duty = Checkpoints(store);
    loop {
        tokio::select! {
            () = grid_wait(CHECK) => {}
            () = duty.0.log_full() => {}
        }
        let store = Arc::clone(&duty.0);
        let demand = demand(TaskRegistry::process());
        let report = tokio::task::spawn_blocking(move || store.checkpoint_if_due(demand)).await;
        match report {
            Err(error) => tracing::warn!("the graph checkpoint stopped: {error}"),
            Ok(Err(error)) => tracing::warn!("the graph log could not be checkpointed: {error}"),
            Ok(Ok(_)) => {}
        }
    }
}

fn maintenance_window() -> bool {
    EcoScheduler::process().maintenance_ok(TaskRegistry::process().quiet_for())
}

async fn indexes(
    graph: Option<GraphWriter>,
    answers: Option<Arc<AnswerCache>>,
    prompts: Option<KeptPrompts>,
    schedule: Schedule,
) {
    let mut last = Instant::now();
    loop {
        grid_wait(schedule.check).await;
        if !schedule.due(last.elapsed(), maintenance_window()) {
            continue;
        }
        last = Instant::now();
        let pass_graph = graph.clone();
        let pass = tokio::task::spawn_blocking(move || {
            lattice_search::hnsw::compact_idle();
            pass_graph.as_ref().map(tidy).transpose()
        });
        match pass.await {
            Err(error) => tracing::warn!("index maintenance failed: {error}"),
            Ok(Err(error)) => tracing::warn!("the graph store could not be tidied: {error}"),
            Ok(Ok(_)) => {}
        }
        if let Some(graph) = &graph {
            index_words(graph).await;
            communities(graph).await;
            vacuum(graph.store()).await;
        }
        if let Some(answers) = answers.clone() {
            sweep(answers).await;
        }
        if let Some(prompts) = prompts.clone() {
            if let Err(error) = tokio::task::spawn_blocking(move || prompts.tidy()).await {
                tracing::warn!("the sweep of kept prompts stopped: {error}");
            }
        }
    }
}

/// Deletes the earlier answers that a withdrawal or their age has ended.
async fn sweep(answers: Arc<AnswerCache>) {
    match tokio::task::spawn_blocking(move || answers.sweep()).await {
        Err(error) => tracing::warn!("the sweep of earlier answers stopped: {error}"),
        Ok(Err(error)) => tracing::warn!("earlier answers could not be deleted: {error}"),
        Ok(Ok(_)) => {}
    }
}

/// Shrinks the file in short slices for as long as nobody needs the machine.
async fn vacuum(store: &Arc<Store>) {
    while maintenance_window() {
        let store = Arc::clone(store);
        match tokio::task::spawn_blocking(move || store.vacuum_slice()).await {
            Ok(Ok(0)) => return,
            Ok(Ok(_)) => tokio::time::sleep(SLICE_REST).await,
            Ok(Err(error)) => {
                tracing::warn!("free pages could not be given back: {error}");
                return;
            }
            Err(error) => {
                tracing::warn!("the vacuum stopped: {error}");
                return;
            }
        }
    }
}

/// Indexes the words of nodes that no commit has indexed yet, in short slices.
///
/// A store from an earlier version has all its nodes waiting here.
async fn index_words(graph: &GraphWriter) {
    loop {
        let graph = graph.clone();
        let slice =
            move || graph.write_txn(|txn| node_terms::catch_up(txn, node_terms::PER_COMMIT));
        match tokio::task::spawn_blocking(slice).await {
            Ok(Ok(0)) => return,
            Ok(Ok(_)) => tokio::time::sleep(SLICE_REST).await,
            Ok(Err(error)) => {
                tracing::warn!("the word index could not be filled in: {error}");
                return;
            }
            Err(error) => {
                tracing::warn!("filling in the word index stopped: {error}");
                return;
            }
        }
    }
}

/// Partitions communities as a whole again where small updates have added up, while nobody needs
/// the machine.
async fn communities(graph: &GraphWriter) {
    while maintenance_window() {
        let graph = graph.clone();
        match tokio::task::spawn_blocking(move || refresh_communities(&graph)).await {
            Ok(Ok(true)) => tokio::time::sleep(SLICE_REST).await,
            Ok(Ok(false)) => return,
            Ok(Err(error)) => {
                tracing::warn!("communities could not be refreshed: {error}");
                return;
            }
            Err(error) => {
                tracing::warn!("refreshing communities stopped: {error}");
                return;
            }
        }
    }
}

/// Refreshes one result that has drifted. False once there is none.
fn refresh_communities(graph: &GraphWriter) -> Result<bool, CoreError> {
    let store = graph.store();
    let Some(result) = store.with_read_conn(|conn| recompute_drifted(conn, now_iso))? else {
        return Ok(false);
    };
    graph.write_txn(|txn| persist_communities(txn, &result))?;
    Ok(true)
}

/// Deletes the commits that no index needs to follow any more, and indexes nobody reads.
fn tidy(graph: &GraphWriter) -> Result<usize, CoreError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let now_ms = i64::try_from(now.as_millis()).unwrap_or(i64::MAX);
    if graph
        .store()
        .with_read_conn(|conn| Ok(holds_stored_snapshots(conn)?))?
    {
        let dropped = graph.write_txn(|conn| Ok(discard_stored_snapshots(conn)?))?;
        tracing::info!("dropped {dropped} vector indexes of an earlier version");
    }
    graph.write_txn(|conn| lattice_graph_store::prune_expired_outbox(conn, now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_store_api::graph::NodeSpec;

    fn graph() -> (tempfile::TempDir, GraphWriter) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
        let graph = GraphWriter::open(store, dir.path().join("blobs")).unwrap();
        (dir, graph)
    }

    fn add(graph: &GraphWriter, id: &str) {
        let node = NodeSpec {
            id: id.into(),
            node_type: "Concept".into(),
            title: id.into(),
            ..NodeSpec::default()
        };
        graph.upsert_nodes(&[node]).unwrap();
    }

    #[test]
    fn a_pass_waits_for_a_quiet_machine_but_not_forever() {
        let at = Duration::from_secs;
        assert!(!SCHEDULE.due(at(599), true));
        assert!(SCHEDULE.due(at(600), true));
        assert!(!SCHEDULE.due(at(3_599), false));
        assert!(SCHEDULE.due(at(3_600), false));
    }

    #[tokio::test]
    async fn nodes_no_commit_has_indexed_are_indexed_in_slices() {
        let (_dir, graph) = graph();
        for id in 0..node_terms::PER_COMMIT + 40 {
            add(&graph, &format!("n{id}"));
        }
        let waiting = |graph: &GraphWriter| graph.store().with_read_conn(node_terms::waiting);
        graph
            .write_txn(|txn| {
                txn.execute("UPDATE node_term_docs SET rules = 0", [])?;
                Ok(())
            })
            .unwrap();
        assert!(waiting(&graph).unwrap() > 0);
        index_words(&graph).await;
        assert_eq!(waiting(&graph).unwrap(), 0);
    }

    #[tokio::test]
    async fn an_old_commit_is_gone_after_a_maintenance_pass() {
        let (_dir, graph) = graph();
        for id in ["a", "b"] {
            add(&graph, id);
        }
        let rows = |graph: &GraphWriter| {
            graph
                .store()
                .with_read_conn(|conn| {
                    Ok(
                        conn.query_row("SELECT COUNT(*) FROM graph_outbox", [], |row| {
                            row.get::<_, i64>(0)
                        })?,
                    )
                })
                .unwrap()
        };
        graph
            .write_txn(|conn| {
                conn.execute("UPDATE graph_outbox SET at_ms = 0", [])?;
                Ok(())
            })
            .unwrap();
        assert!(rows(&graph) >= 2);
        let often = Duration::from_millis(10);
        let schedule = Schedule {
            check: often,
            quiet: often,
            latest: often,
        };
        let upkeep = tokio::spawn(indexes(Some(graph.clone()), None, None, schedule));
        for _ in 0..200 {
            tokio::time::sleep(often).await;
            if rows(&graph) == 1 {
                break;
            }
        }
        upkeep.abort();
        assert_eq!(rows(&graph), 1);
    }

    #[test]
    fn indexes_an_earlier_version_kept_in_the_store_are_dropped() {
        let (_dir, graph) = graph();
        graph
            .write_txn(|conn| {
                conn.execute(
                    "INSERT INTO hnsw_snapshots VALUES('k', 'personal', 'm', 2, 'w', 0, x'00', 't')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        let held = || {
            graph
                .store()
                .with_read_conn(|conn| Ok(holds_stored_snapshots(conn)?))
                .unwrap()
        };
        assert!(held());
        tidy(&graph).unwrap();
        assert!(!held());
        tidy(&graph).unwrap();
    }

    #[test]
    fn communities_that_drifted_are_partitioned_and_stored_again() {
        use lattice_search::communities::{communities_for, load_persisted};
        let (_dir, graph) = graph();
        let look = || {
            graph
                .store()
                .with_read_conn(|conn| communities_for(conn, "personal", None, false, now_iso))
                .unwrap()
                .0
        };
        for id in 0..10 {
            add(&graph, &format!("a{id}"));
        }
        assert_eq!(look().drift.updates, 0);
        assert!(!refresh_communities(&graph).unwrap());
        for id in 0..10 {
            add(&graph, &format!("b{id}"));
        }
        assert!(look().has_drifted());
        assert!(refresh_communities(&graph).unwrap());
        assert!(!refresh_communities(&graph).unwrap());
        assert_eq!(look().drift.updates, 0);
        let stored = graph
            .store()
            .with_read_conn(|conn| load_persisted(conn, "personal"))
            .unwrap();
        assert_eq!(stored.len(), look().summaries.len());
    }

    #[tokio::test]
    async fn stopping_hands_the_checkpoints_back_to_the_writers() {
        let (_dir, graph) = graph();
        let checkpoints_itself = |graph: &GraphWriter| {
            graph
                .store()
                .with_write_conn(|conn| {
                    Ok(conn
                        .query_row("PRAGMA wal_autocheckpoint", [], |row| row.get::<_, i64>(0))?
                        > 0)
                })
                .unwrap()
        };
        assert!(checkpoints_itself(&graph));
        let upkeep = Upkeep::start(Some(graph.clone()), None, None);
        for _ in 0..200 {
            if !checkpoints_itself(&graph) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!checkpoints_itself(&graph));
        add(&graph, "a");
        upkeep.stop().await;
        assert!(checkpoints_itself(&graph));
    }

    #[tokio::test]
    async fn demand_follows_the_registered_work() {
        let registry = TaskRegistry::default();
        assert_eq!(demand(&registry), Demand::Idle);
        let quiet = registry.spawn("q", WorkClass::Background, std::future::pending::<()>());
        assert_eq!(demand(&registry), Demand::Background);
        let asked = registry.spawn("d", WorkClass::Interactive, std::future::pending::<()>());
        assert_eq!(demand(&registry), Demand::Interactive);
        asked.abort();
        let _ = asked.await;
        assert_eq!(demand(&registry), Demand::Background);
        quiet.abort();
        let _ = quiet.await;
        assert_eq!(demand(&registry), Demand::Idle);
    }
}
