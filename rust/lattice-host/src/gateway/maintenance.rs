//! Background upkeep of the graph store and its vector indexes.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lattice_base::store::CoreError;
use lattice_knowledge::graph_write::GraphWriter;

/// How long the upkeep rests between two passes.
pub(super) const INTERVAL: Duration = Duration::from_secs(60);

/// Repeats the upkeep after every `interval` until the task is aborted.
pub(super) async fn run(graph: Option<GraphWriter>, interval: Duration) {
    loop {
        tokio::time::sleep(interval).await;
        let graph = graph.clone();
        let pass = tokio::task::spawn_blocking(move || {
            lattice_search::hnsw::compact_idle();
            graph.as_ref().map(prune).transpose()
        });
        match pass.await {
            Err(error) => tracing::warn!("index maintenance failed: {error}"),
            Ok(Err(error)) => tracing::warn!("the graph outbox could not be pruned: {error}"),
            Ok(Ok(_)) => {}
        }
    }
}

/// Deletes the commits that no index needs to follow any more.
fn prune(graph: &GraphWriter) -> Result<usize, CoreError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let now_ms = i64::try_from(now.as_millis()).unwrap_or(i64::MAX);
    graph.write_txn(|conn| lattice_knowledge::prune_expired_outbox(conn, now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_knowledge::graph_write::types::NodeSpec;
    use std::sync::Arc;

    #[tokio::test]
    async fn an_old_commit_is_gone_after_a_maintenance_pass() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            Arc::new(lattice_base::store::Store::open(&dir.path().join("graph.sqlite")).unwrap());
        let graph = GraphWriter::open(store, dir.path().join("blobs")).unwrap();
        for id in ["a", "b"] {
            let node = NodeSpec {
                id: id.into(),
                node_type: "Concept".into(),
                title: id.into(),
                ..NodeSpec::default()
            };
            graph.upsert_nodes(&[node]).unwrap();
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
        let upkeep = tokio::spawn(run(Some(graph.clone()), Duration::from_millis(10)));
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            if rows(&graph) == 1 {
                break;
            }
        }
        upkeep.abort();
        assert_eq!(rows(&graph), 1);
    }
}
