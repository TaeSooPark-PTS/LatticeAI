use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use lattice_base::pyjson::OrderedMap;
use lattice_graph_store::graph_write::{Clock, SystemClock};
use serde_json::{json, Map, Value};

use super::LocalFilesState;
use crate::worker::NoteIngestor;
use lattice_ingest_pipeline::watch::{interval_from_env, Snapshot, WatchConfig, WatchScanner};

#[path = "watch_deliver.rs"]
mod watch_deliver;
use watch_deliver::{deliver, Delivered};

fn watch_path(data_dir: &Path) -> PathBuf {
    data_dir.join("folder_watch.json")
}

fn watch_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("folder_watch_state.json")
}

fn read_watch_state(data_dir: &Path) -> Map<String, Value> {
    std::fs::read_to_string(watch_state_path(data_dir))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn write_watch_state(data_dir: &Path, state: &Map<String, Value>) {
    let _ = std::fs::create_dir_all(data_dir);
    let text =
        serde_json::to_string_pretty(&Value::Object(state.clone())).unwrap_or_else(|_| "{}".into());
    lattice_auth::atomic::write_text(&watch_state_path(data_dir), &text);
}

fn load_watch_catalog(data_dir: &Path) -> Result<Value, String> {
    let path = watch_path(data_dir);
    if !path.exists() {
        return Ok(json!({"watches": []}));
    }
    let raw = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let parsed: Value = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
    match parsed.get("watches") {
        Some(Value::Array(_)) => Ok(parsed),
        _ => Err("watch catalog is malformed".into()),
    }
}

fn save_watch_catalog(data_dir: &Path, stored: &Value) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|error| error.to_string())?;
    let text = serde_json::to_string_pretty(stored).map_err(|error| error.to_string())?;
    lattice_auth::atomic::try_write_text(&watch_path(data_dir), &text)
        .map_err(|error| error.to_string())
}

fn stored_watches(data_dir: &Path) -> Vec<Value> {
    load_watch_catalog(data_dir)
        .ok()
        .and_then(|value| value.get("watches").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

fn catalog_lock() -> std::sync::MutexGuard<'static, ()> {
    static CATALOG: Mutex<()> = Mutex::new(());
    CATALOG.lock().unwrap_or_else(|error| error.into_inner())
}

pub(super) fn workspace(entry: &Value) -> &str {
    entry["workspace_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .unwrap_or("personal")
}

pub(super) fn authorized(entry: &Value, user: &str, scope: &str) -> bool {
    !user.is_empty() && workspace(entry) == scope && entry["owner"].as_str() == Some(user)
}

pub(super) fn desired(entry: &Value) -> bool {
    entry["enabled"].as_bool() == Some(true) && entry["paused"].as_bool() != Some(true)
}

fn scheduled(data_dir: &Path, entry: &Value) -> bool {
    let id = &entry["id"];
    stored_watches(data_dir).iter().any(|latest| {
        &latest["id"] == id && desired(latest) && (latest["kind"] != "vault" || vault_watch_on())
    })
}

pub(super) fn set_desired(
    state: &Arc<LocalFilesState>,
    id: &str,
    user: &str,
    scope: &str,
    enabled: bool,
) -> Result<Value, super::local::IndexingError> {
    use super::local::IndexingError;

    let data = state.config.data_dir();
    let (source, changed) = {
        let _guard = catalog_lock();
        let mut watches = stored_watches(data);
        let entry = watches
            .iter_mut()
            .find(|watch| watch["id"] == id && authorized(watch, user, scope))
            .ok_or(IndexingError::NotFound)?;
        if state.graph().is_none() {
            return Err(IndexingError::Unavailable);
        }
        if desired(entry) != enabled {
            entry["enabled"] = json!(enabled);
            entry["paused"] = json!(false);
            let source = entry.clone();
            let destination = watch_path(data);
            let temporary = destination.with_extension("tmp");
            let bytes = serde_json::to_vec_pretty(&json!({"watches": watches}))
                .map_err(|_| IndexingError::Unavailable)?;
            std::fs::write(&temporary, bytes)
                .and_then(|()| std::fs::rename(&temporary, destination))
                .map_err(|_| IndexingError::Unavailable)?;
            (source, true)
        } else {
            (entry.clone(), false)
        }
    };
    if enabled && (source["kind"] != "vault" || vault_watch_on()) {
        ensure_poller(state);
        if changed {
            let state = Arc::clone(state);
            lattice_base::resource::tasks::spawn_service(
                "ingest.watch",
                lattice_base::resource::WorkClass::Background,
                async move {
                    scan_watches(&state).await;
                },
            );
        }
    }
    Ok(json!({
        "status": "ok",
        "source": {"id": id, "source_id": id, "watch_enabled": enabled},
        "watch": {
            "available": polling_now(data),
            "watching": scheduled(data, &source) && polling_now(data),
            "source_id": id,
        }
    }))
}

fn merged_watch(entry: &Value, state: &Map<String, Value>) -> Value {
    let id = entry.get("id").and_then(Value::as_str).unwrap_or_default();
    let runtime = state.get(id).and_then(Value::as_object);
    let field = |key: &str, fallback: Value| -> Value {
        runtime
            .and_then(|map| map.get(key))
            .cloned()
            .unwrap_or(fallback)
    };
    let mut merged = OrderedMap::new();
    for key in [
        "id",
        "path",
        "owner",
        "workspace_id",
        "recursive",
        "kind",
        "enabled",
        "paused",
        "created_at",
    ] {
        merged.insert(key, entry.get(key).cloned().unwrap_or(Value::Null));
    }
    merged.insert("last_scan_at", field("last_scan_at", Value::Null));
    merged.insert("last_result", field("last_result", Value::Null));
    merged.insert("last_errors", field("last_errors", json!([])));
    merged.insert("tracked_files", field("tracked_files", json!(0)));
    serde_json::to_value(merged).unwrap_or(Value::Null)
}

pub(super) fn read_watch_file(data_dir: &Path) -> Value {
    let state = read_watch_state(data_dir);
    let watches: Vec<Value> = stored_watches(data_dir)
        .iter()
        .map(|entry| merged_watch(entry, &state))
        .collect();
    let enabled = watches.iter().filter(|watch| desired(watch)).count();
    json!({
        "enabled_count": enabled,
        "polling": polling_now(data_dir),
        "interval_seconds": interval_from_env().as_secs_f64(),
        "watches": watches,
        "kinds": ["folder", "vault"],
        "vault_watch": {
            "name": "vault_watch",
            "flag": "LATTICEAI_VAULT_WATCH",
            "enabled": vault_watch_on(),
            "default": false,
            "source": if std::env::var("LATTICEAI_VAULT_WATCH").is_ok() { "env" } else { "default" },
            "detail": "Watching an external vault re-syncs it in the background; it is off until you turn it on.",
            "bridge_wired": true
        },
        "note": "Watch mode is opt-in and off by default. Incremental OS events sync edits/moves and reconcile deleted files cleanly."
    })
}

fn now_iso(state: &LocalFilesState) -> String {
    match state.graph() {
        Some(graph) => graph.clock().now_iso(),
        None => SystemClock.now_iso(),
    }
}

pub(super) fn enable_watch(
    state: &LocalFilesState,
    path: &str,
    kind: &str,
    recursive: bool,
    owner: &str,
    workspace_id: Option<&str>,
) -> Value {
    let data_dir = state.config.data_dir().to_path_buf();
    let _guard = catalog_lock();
    let mut stored = match load_watch_catalog(&data_dir) {
        Ok(stored) => stored,
        Err(detail) => return json!({"status": "error", "detail": detail}),
    };
    let mut runtime = read_watch_state(&data_dir);
    let existing_idx = stored
        .get("watches")
        .and_then(Value::as_array)
        .and_then(|watches| {
            watches.iter().position(|entry| {
                entry.get("path").and_then(Value::as_str) == Some(path)
                    && entry.get("owner").and_then(Value::as_str) == Some(owner)
                    && workspace(entry) == workspace_id.unwrap_or("personal")
            })
        });
    if let Some(idx) = existing_idx {
        let entry = &mut stored["watches"][idx];
        if desired(entry) {
            return json!({
                "status": "ok",
                "watch": merged_watch(entry, &runtime),
                "already_watching": true,
            });
        }
        entry["enabled"] = json!(true);
        entry["paused"] = json!(false);
        let updated = entry.clone();
        if let Err(detail) = save_watch_catalog(&data_dir, &stored) {
            return json!({"status": "error", "detail": detail});
        }
        if let Some(id) = updated.get("id").and_then(Value::as_str) {
            record_baseline(&mut runtime, id, path, recursive);
            write_watch_state(&data_dir, &runtime);
        }
        return json!({
            "status": "ok",
            "watch": merged_watch(&updated, &runtime),
            "already_watching": false,
        });
    }
    let id = format!("watch_{}", super::token_urlsafe(6));
    let entry = json!({
        "id": id,
        "path": path,
        "owner": owner,
        "workspace_id": workspace_id,
        "recursive": recursive,
        "kind": kind,
        "enabled": true,
        "created_at": now_iso(state),
    });
    if let Some(Value::Array(watches)) = stored.get_mut("watches") {
        watches.push(entry.clone());
    } else {
        stored = json!({"watches": [entry.clone()]});
    }
    if let Err(detail) = save_watch_catalog(&data_dir, &stored) {
        return json!({"status": "error", "detail": detail});
    }
    record_baseline(&mut runtime, &id, path, recursive);
    write_watch_state(&data_dir, &runtime);
    json!({
        "status": "ok",
        "watch": merged_watch(&entry, &runtime),
        "already_watching": false,
    })
}

fn record_baseline(runtime: &mut Map<String, Value>, id: &str, path: &str, recursive: bool) {
    let mut scanner = WatchScanner::new(path, watch_config(recursive));
    let tracked = scanner.take_baseline().unwrap_or(0);
    let entry = runtime
        .entry(id.to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut();
    let Some(entry) = entry else {
        return;
    };
    entry.insert(
        "snapshot".into(),
        serde_json::to_value(scanner.snapshot()).unwrap_or_else(|_| json!({})),
    );
    entry.insert("tracked_files".into(), json!(tracked));
    entry.entry("last_scan_at").or_insert(Value::Null);
    entry.entry("last_result").or_insert(Value::Null);
    entry.entry("last_errors").or_insert(json!([]));
}

fn watch_config(recursive: bool) -> WatchConfig {
    WatchConfig {
        recursive,
        ..WatchConfig::default()
    }
}

pub(super) fn disable_watch(data_dir: &Path, watch_id: &str, path: &str) -> Option<Value> {
    let _guard = catalog_lock();
    let mut stored = load_watch_catalog(data_dir).ok()?;
    let runtime = read_watch_state(data_dir);
    let watches = stored.get_mut("watches")?.as_array_mut()?;
    let hit = |watch: &Value| {
        let id_hit =
            !watch_id.is_empty() && watch.get("id").and_then(Value::as_str) == Some(watch_id);
        let path_hit = !path.is_empty() && watch.get("path").and_then(Value::as_str) == Some(path);
        id_hit || path_hit
    };
    let removed = watches.iter().find(|watch| hit(watch)).cloned()?;
    watches.retain(|watch| !hit(watch));
    save_watch_catalog(data_dir, &stored).ok()?;
    let mut state = runtime.clone();
    if let Some(id) = removed.get("id").and_then(Value::as_str) {
        state.remove(id);
    }
    write_watch_state(data_dir, &state);
    if stored_watches(data_dir).is_empty() {
        stop_poller(data_dir);
    }
    Some(json!({"status": "ok", "watch": merged_watch(&removed, &runtime)}))
}

pub(super) fn vault_watch_on() -> bool {
    matches!(
        std::env::var("LATTICEAI_VAULT_WATCH")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn pollers() -> &'static Mutex<HashMap<PathBuf, tokio::sync::watch::Sender<bool>>> {
    static POLLERS: OnceLock<Mutex<HashMap<PathBuf, tokio::sync::watch::Sender<bool>>>> =
        OnceLock::new();
    POLLERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn polling_now(data_dir: &Path) -> bool {
    pollers()
        .lock()
        .map(|live| {
            live.get(data_dir)
                .is_some_and(|stop| stop.receiver_count() > 0)
        })
        .unwrap_or(false)
}

fn stop_poller(data_dir: &Path) {
    if let Ok(mut live) = pollers().lock() {
        if let Some(stop) = live.remove(data_dir) {
            let _ = stop.send(true);
        }
    }
}

pub(super) fn ensure_poller(state: &Arc<LocalFilesState>) -> bool {
    let data_dir = state.config.data_dir().to_path_buf();
    if tokio::runtime::Handle::try_current().is_err() {
        return false;
    }
    let Ok(mut live) = pollers().lock() else {
        return false;
    };
    if live
        .get(&data_dir)
        .is_some_and(|stop| stop.receiver_count() > 0)
    {
        return true;
    }
    let (stop, mut stop_rx) = tokio::sync::watch::channel(false);
    live.insert(data_dir, stop);
    drop(live);
    let state = Arc::clone(state);
    let interval = interval_from_env();
    let event_tick = std::time::Duration::from_secs(2).min(interval);
    lattice_base::resource::tasks::spawn_service(
        "ingest.watch",
        lattice_base::resource::WorkClass::Background,
        async move {
            let engines: Arc<
                Mutex<
                    HashMap<
                        String,
                        lattice_ingest_pipeline::incremental_watch::DebouncedWatchEngine,
                    >,
                >,
            > = Arc::new(Mutex::new(HashMap::new()));
            let mut last_reconcile = std::time::Instant::now();
            loop {
                tokio::select! {
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() {
                            return;
                        }
                    }
                    () = tokio::time::sleep(event_tick) => {
                        let data_dir = state.config.data_dir().to_path_buf();
                        let engines_ref = Arc::clone(&engines);
                        let batches: Vec<(String, lattice_ingest_pipeline::incremental_watch::WatchBatch)> =
                            tokio::task::spawn_blocking(move || {
                                let now_ms = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis() as u64)
                                    .unwrap_or(0);
                                let Ok(mut guard) = engines_ref.lock() else {
                                    return Vec::new();
                                };
                                sync_os_watch_engines(&data_dir, &mut guard);
                                let mut out = Vec::new();
                                for (watch_id, engine) in guard.iter_mut() {
                                    let batch = engine.poll_batch(now_ms, false);
                                    if !batch.is_empty() {
                                        out.push((watch_id.clone(), batch));
                                    }
                                }
                                out
                            })
                            .await
                            .unwrap_or_default();
                        if !batches.is_empty() {
                            if let Some(graph) = state.graph().cloned() {
                                let mut ingestor = NoteIngestor::new(graph).with_text_models(state.text_models().clone());
                                if let Some(seam) = state.seam() {
                                    ingestor = ingestor.with_seam(seam.clone());
                                }
                                let watches = stored_watches(state.config.data_dir());
                                for (wid, batch) in &batches {
                                    if let Some(entry) = watches.iter().find(|w| w.get("id").and_then(Value::as_str) == Some(wid.as_str())) {
                                        if !scheduled(state.config.data_dir(), entry) {
                                            continue;
                                        }
                                        let root = entry.get("path").and_then(Value::as_str).unwrap_or("");
                                        let owner = entry.get("owner").and_then(Value::as_str);
                                        let ws = entry.get("workspace_id").and_then(Value::as_str);
                                        for mv in &batch.moves {
                                            if !scheduled(state.config.data_dir(), entry) {
                                                break;
                                            }
                                            let _ = watch_deliver::deliver_moved_file(
                                                &ingestor,
                                                state.seam(),
                                                Path::new(root),
                                                &mv.to,
                                                &mv.from,
                                                owner,
                                                ws,
                                            )
                                            .await;
                                        }
                                    }
                                }
                            }
                            scan_watches(&state).await;
                            last_reconcile = std::time::Instant::now();
                        } else if last_reconcile.elapsed() >= interval {
                            scan_watches(&state).await;
                            last_reconcile = std::time::Instant::now();
                        }
                    }
                }
            }
        },
    );
    true
}

fn sync_os_watch_engines(
    data_dir: &Path,
    engines: &mut HashMap<String, lattice_ingest_pipeline::incremental_watch::DebouncedWatchEngine>,
) {
    let active_watches = stored_watches(data_dir);
    let mut active_ids = std::collections::BTreeSet::new();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    for entry in &active_watches {
        if !scheduled(data_dir, entry) {
            continue;
        }
        let id = entry.get("id").and_then(Value::as_str).unwrap_or_default();
        let root = entry
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if id.is_empty() || root.is_empty() {
            continue;
        }
        active_ids.insert(id.to_string());
        if !engines.contains_key(id) {
            let recursive = entry
                .get("recursive")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let cfg = lattice_ingest_pipeline::incremental_watch::DebouncedWatchConfig {
                watch: watch_config(recursive),
                ..lattice_ingest_pipeline::incremental_watch::DebouncedWatchConfig::default()
            };
            let mut engine = lattice_ingest_pipeline::incremental_watch::DebouncedWatchEngine::new(
                root, cfg, now_ms,
            );
            let _ = engine.start_os_watcher();
            engines.insert(id.to_string(), engine);
        }
    }
    engines.retain(|id, _| active_ids.contains(id));
}

pub fn resume_watches(state: &Arc<LocalFilesState>) -> bool {
    let has_watches = stored_watches(state.config.data_dir()).iter().any(|watch| {
        watch
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    has_watches && ensure_poller(state)
}

pub async fn scan_watches(state: &Arc<LocalFilesState>) -> Value {
    let data_dir = state.config.data_dir().to_path_buf();
    let Some(graph) = state.graph().cloned() else {
        return json!({"status": "unavailable", "detail": "the Brain is not wired", "watches": []});
    };
    let _scan = state.watch_scan.lock().await;
    let mut ingestor = NoteIngestor::new(graph).with_text_models(state.text_models().clone());
    if let Some(seam) = state.seam() {
        ingestor = ingestor.with_seam(seam.clone());
    }
    let mut runtime = read_watch_state(&data_dir);
    let mut reports = Vec::new();
    for entry in stored_watches(&data_dir) {
        if !scheduled(&data_dir, &entry) {
            continue;
        }
        let report = scan_one_watch(state, &ingestor, &entry, &mut runtime, &now_iso(state)).await;
        reports.push(report);
    }
    let _guard = catalog_lock();
    let mut latest = read_watch_state(&data_dir);
    for report in &reports {
        if let Some(id) = report.get("id").and_then(Value::as_str) {
            if stored_watches(&data_dir)
                .iter()
                .any(|entry| entry["id"] == id)
            {
                if let Some(snapshot) = runtime.remove(id) {
                    latest.insert(id.to_string(), snapshot);
                }
            }
        }
    }
    write_watch_state(&data_dir, &latest);
    json!({"status": "ok", "watches": reports})
}

async fn scan_one_watch(
    state: &Arc<LocalFilesState>,
    ingestor: &NoteIngestor,
    entry: &Value,
    runtime: &mut Map<String, Value>,
    now: &str,
) -> Value {
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let root = entry
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let recursive = entry
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let owner = entry.get("owner").and_then(Value::as_str);
    let workspace_id = entry.get("workspace_id").and_then(Value::as_str);
    let snapshot: Snapshot = runtime
        .get(&id)
        .and_then(|value| value.get("snapshot"))
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();

    let mut scanner = WatchScanner::with_snapshot(root, watch_config(recursive), snapshot.clone());
    let diff = match scanner.scan_once() {
        Ok(diff) => diff,
        Err(error) => {
            let failure = json!({
                "id": id,
                "status": "failed",
                "scanned": 0,
                "skipped": 0,
                "skipped_unchanged": 0,
                "ingested": 0,
                "reingested": 0,
                "failed": 0,
                "removed": 0,
                "deleted": [],
                "detail": error.to_string(),
            });
            record_report(runtime, &id, scanner.snapshot(), now, &failure, &[]);
            return failure;
        }
    };

    let scanned = scanner.snapshot().len();
    let stamp_skipped = scanned.saturating_sub(diff.pending.len());
    let mut ingested = 0usize;
    let mut hash_skipped = 0usize;
    let mut errors: Vec<Value> = Vec::new();
    let mut in_flight = tokio::task::JoinSet::new();
    let root_path = PathBuf::from(root);
    let watch_id = id.clone();
    let owner_s = owner.map(str::to_string);
    let workspace_s = workspace_id.map(str::to_string);
    let store = state.store.clone();
    let seam = state.seam().cloned();
    let mut scheduled_count = 0;
    for relative in &diff.pending {
        while in_flight.len() >= crate::worker::INGEST_INFLIGHT {
            collect_watch_join(
                &mut in_flight,
                &mut ingested,
                &mut hash_skipped,
                &mut errors,
            )
            .await;
        }
        let _guard = catalog_lock();
        if !scheduled(state.config.data_dir(), entry) {
            break;
        }
        scheduled_count += 1;
        let ingestor = ingestor.clone();
        let store = store.clone();
        let seam = seam.clone();
        let root_path = root_path.clone();
        let relative = relative.clone();
        let watch_id = watch_id.clone();
        let owner_s = owner_s.clone();
        let workspace_s = workspace_s.clone();
        in_flight.spawn(async move {
            let result = deliver(
                &ingestor,
                store.as_deref(),
                seam.as_ref(),
                &root_path,
                &relative,
                &watch_id,
                owner_s.as_deref(),
                workspace_s.as_deref(),
            )
            .await;
            (relative, result)
        });
    }
    while !in_flight.is_empty() {
        collect_watch_join(
            &mut in_flight,
            &mut ingested,
            &mut hash_skipped,
            &mut errors,
        )
        .await;
    }
    let skipped = stamp_skipped + hash_skipped;
    let allow_prune = scheduled(state.config.data_dir(), entry);
    let pruned = if diff.removed.is_empty() || !allow_prune {
        json!({"status": "ok", "files": [], "removed": {"nodes": 0}})
    } else {
        let scope = super::prune::PruneScope::Watch {
            owner: owner.filter(|value| !value.is_empty()),
            workspace_id: workspace_id.filter(|value| !value.is_empty()),
        };
        super::prune::prune_deleted(ingestor.graph(), Path::new(root), true, scope)
            .unwrap_or_else(|detail| json!({"status": "error", "detail": detail}))
    };
    let status = if errors.is_empty() {
        "ok"
    } else if ingested > 0 || skipped > 0 {
        "partial"
    } else {
        "failed"
    };
    let mut next_snapshot = scanner.snapshot().clone();
    let completed: std::collections::HashSet<_> =
        diff.pending.iter().take(scheduled_count).collect();
    let deferred_changes = diff
        .added
        .iter()
        .chain(&diff.changed)
        .filter(|path| !completed.contains(path));
    let deferred_deletions = diff.removed.iter().filter(|_| !allow_prune);
    for relative in deferred_changes.chain(deferred_deletions) {
        if let Some(previous) = snapshot.get(relative) {
            next_snapshot.insert(relative.clone(), *previous);
        } else {
            next_snapshot.remove(relative);
        }
    }
    let report = json!({
        "id": id,
        "status": status,
        "scanned": scanned,
        "skipped": skipped,
        "skipped_unchanged": skipped,
        "ingested": ingested,
        "reingested": ingested,
        "failed": errors.len(),
        "removed": diff.removed.len(),
        "deleted": diff.removed,
        "pruned": pruned,
        "truncated": diff.truncated,
    });
    record_report(runtime, &id, &next_snapshot, now, &report, &errors);
    report
}

fn record_report(
    runtime: &mut Map<String, Value>,
    id: &str,
    snapshot: &Snapshot,
    now: &str,
    report: &Value,
    errors: &[Value],
) {
    let entry = runtime
        .entry(id.to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut();
    let Some(entry) = entry else {
        return;
    };
    entry.insert(
        "snapshot".into(),
        serde_json::to_value(snapshot).unwrap_or_else(|_| json!({})),
    );
    entry.insert("tracked_files".into(), json!(snapshot.len()));
    entry.insert("last_scan_at".into(), json!(now));
    entry.insert("last_result".into(), report.clone());
    entry.insert(
        "last_errors".into(),
        json!(errors.iter().take(3).collect::<Vec<_>>()),
    );
}

async fn collect_watch_join(
    in_flight: &mut tokio::task::JoinSet<(String, Result<Delivered, String>)>,
    ingested: &mut usize,
    hash_skipped: &mut usize,
    errors: &mut Vec<Value>,
) {
    let Some(joined) = in_flight.join_next().await else {
        return;
    };
    match joined {
        Ok((_, Ok(Delivered::Ingested))) => *ingested += 1,
        Ok((_, Ok(Delivered::Skipped))) => *hash_skipped += 1,
        Ok((relative, Err(detail))) => errors.push(json!({"path": relative, "detail": detail})),
        Err(error) => errors.push(json!({"path": "", "detail": error.to_string()})),
    }
}
