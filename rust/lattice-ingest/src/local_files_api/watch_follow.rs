//! The loop behind the watched folders. It sleeps until a file changes, the list of folders does,
//! or the shared clock says it is time to compare the folders with the last scan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_base::runtime::lock;
use lattice_ingest_pipeline::incremental_watch::{
    DebouncedWatchConfig, DebouncedWatchEngine, WatchBatch,
};
use serde_json::Value;
use tokio::sync::{watch, Notify};

use super::{scan_watches, scheduled, stored_watches, watch_config, watch_deliver};
use crate::local_files_api::LocalFilesState;
use crate::worker::NoteIngestor;

/// A file is read once it has been still for a moment longer than the engine's own debounce.
const SETTLE: Duration = Duration::from_millis(400);
/// The pause where the system reports no changes, and after a change that led to nothing.
const POLL: Duration = Duration::from_secs(2);

type Engines = HashMap<String, DebouncedWatchEngine>;

/// What one look at the engines found.
#[derive(Default)]
struct Look {
    batches: Vec<(String, WatchBatch)>,
    queued: bool,
    told_by_system: bool,
}

/// Why the next look happens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Changes still wait for their file to settle.
    Settling,
    /// Nothing is pending and the system reports what changes.
    Told,
    /// At least one folder has to be looked at by the clock.
    Polled,
}

impl Next {
    fn after(look: &Look) -> Self {
        match look {
            Look { queued: true, .. } => Self::Settling,
            Look {
                told_by_system: true,
                ..
            } => Self::Told,
            _ => Self::Polled,
        }
    }

    async fn wait(self, wake: &Notify, interval: Duration) {
        match self {
            Self::Settling => tokio::time::sleep(SETTLE).await,
            Self::Told => {
                tokio::select! {
                    () = wake.notified() => tokio::time::sleep(SETTLE).await,
                    () = lattice_base::resource::grid_wait(interval) => {}
                }
            }
            Self::Polled => {
                tokio::select! {
                    () = wake.notified() => tokio::time::sleep(SETTLE).await,
                    () = tokio::time::sleep(POLL.min(interval)) => {}
                }
            }
        }
    }
}

pub(super) async fn follow(
    state: Arc<LocalFilesState>,
    mut stop: watch::Receiver<bool>,
    wake: Arc<Notify>,
    interval: Duration,
) {
    let engines: Arc<Mutex<Engines>> = Arc::default();
    let mut compared = Instant::now();
    loop {
        let look = look(&state, &engines, &wake).await;
        let found = !look.batches.is_empty();
        let next = Next::after(&look);
        if found {
            deliver_moves(&state, &look.batches).await;
        }
        if found || compared.elapsed() >= interval {
            scan_watches(&state).await;
            compared = Instant::now();
        }
        let rest = async {
            if next == Next::Told && !found {
                tokio::time::sleep(POLL.saturating_sub(SETTLE).min(interval)).await;
            }
            next.wait(&wake, interval).await;
        };
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    return;
                }
            }
            () = rest => {}
        }
    }
}

async fn look(
    state: &Arc<LocalFilesState>,
    engines: &Arc<Mutex<Engines>>,
    wake: &Arc<Notify>,
) -> Look {
    let data_dir = state.config.data_dir().to_path_buf();
    let engines = Arc::clone(engines);
    let wake = Arc::clone(wake);
    tokio::task::spawn_blocking(move || {
        let mut engines = lock(&engines);
        sync_engines(&data_dir, &mut engines, &wake);
        let now = now_ms();
        let mut look = Look {
            told_by_system: engines.values().all(DebouncedWatchEngine::follows_events),
            ..Look::default()
        };
        for (id, engine) in engines.iter_mut() {
            let batch = engine.poll_batch(now, false);
            look.queued |= batch.remaining_queued > 0;
            if !batch.is_empty() {
                look.batches.push((id.clone(), batch));
            }
        }
        look
    })
    .await
    .unwrap_or_default()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

fn sync_engines(data_dir: &Path, engines: &mut Engines, wake: &Arc<Notify>) {
    let mut active = std::collections::BTreeSet::new();
    for entry in stored_watches(data_dir) {
        if !scheduled(data_dir, &entry) {
            continue;
        }
        let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or_default();
        let (id, root) = (text("id"), text("path"));
        if id.is_empty() || root.is_empty() {
            continue;
        }
        active.insert(id.to_string());
        if engines.contains_key(id) {
            continue;
        }
        let recursive = entry
            .get("recursive")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let config = DebouncedWatchConfig {
            watch: watch_config(recursive),
            ..DebouncedWatchConfig::default()
        };
        let mut engine = DebouncedWatchEngine::new(root, config, now_ms());
        let wake = Arc::clone(wake);
        let _polled_without_it = engine.start_os_watcher_with(move || wake.notify_one());
        engines.insert(id.to_string(), engine);
    }
    engines.retain(|id, _| active.contains(id));
}

async fn deliver_moves(state: &Arc<LocalFilesState>, batches: &[(String, WatchBatch)]) {
    let Some(graph) = state.graph().cloned() else {
        return;
    };
    let mut ingestor = NoteIngestor::new(graph).with_text_models(state.text_models().clone());
    if let Some(seam) = state.seam() {
        ingestor = ingestor.with_seam(seam.clone());
    }
    let data_dir = state.config.data_dir();
    let watches = stored_watches(data_dir);
    for (id, batch) in batches {
        let Some(entry) = watches
            .iter()
            .find(|watch| watch.get("id").and_then(Value::as_str) == Some(id.as_str()))
        else {
            continue;
        };
        let text = |key: &str| entry.get(key).and_then(Value::as_str);
        let root = PathBuf::from(text("path").unwrap_or_default());
        for moved in &batch.moves {
            if !scheduled(data_dir, entry) {
                break;
            }
            let _ = watch_deliver::deliver_moved_file(
                &ingestor,
                state.seam(),
                &root,
                &moved.to,
                &moved.from,
                text("owner"),
                text("workspace_id"),
            )
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look_with(queued: bool, told_by_system: bool) -> Look {
        Look {
            queued,
            told_by_system,
            ..Look::default()
        }
    }

    #[test]
    fn the_loop_polls_only_where_the_system_is_silent() {
        assert!(Next::after(&look_with(true, true)) == Next::Settling);
        assert!(Next::after(&look_with(false, true)) == Next::Told);
        assert!(Next::after(&look_with(false, false)) == Next::Polled);
    }

    #[tokio::test]
    async fn a_reported_change_ends_the_rest_long_before_the_clock_does() {
        let wake = Notify::new();
        wake.notify_one();
        let started = Instant::now();
        Next::Told.wait(&wake, Duration::from_secs(3600)).await;
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
