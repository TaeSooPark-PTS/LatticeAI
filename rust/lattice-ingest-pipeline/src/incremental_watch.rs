use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use notify::{
    Config as NotifyConfig, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};

use crate::watch::{ScanDiff, WatchConfig, WatchScanner};
fn digest_file(root: &Path, rel: &str, config: &WatchConfig) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let file = crate::watch::watched_file(root, rel, config)?;
    let mut hash = Sha256::new();
    let mut limited = file.take(config.max_file_bytes.saturating_add(1));
    let mut buffer = [0u8; 16384];
    loop {
        let size = limited.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        if limited.limit() == 0 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        hash.update(&buffer[..size]);
    }
    Ok(lattice_base::runtime::hex_lower(&hash.finalize()))
}

#[derive(Debug, Clone)]
pub struct DebouncedWatchConfig {
    pub debounce_window_ms: u64,
    pub max_batch_size: usize,
    pub reconcile_interval_ms: u64,
    pub watch: WatchConfig,
}

impl Default for DebouncedWatchConfig {
    fn default() -> Self {
        Self {
            debounce_window_ms: 350,
            max_batch_size: 64,
            reconcile_interval_ms: 60_000,
            watch: WatchConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawFsChange {
    Touched(String),
    Removed(String),
    Moved { from: String, to: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedMove {
    pub from: String,
    pub to: String,
    pub content_sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchBatch {
    pub upserts: Vec<String>,
    pub removals: Vec<String>,
    pub moves: Vec<DetectedMove>,
    pub reconciled: bool,
    pub remaining_queued: usize,
}

impl WatchBatch {
    pub fn is_empty(&self) -> bool {
        self.upserts.is_empty() && self.removals.is_empty() && self.moves.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingOp {
    Upsert,
    Remove,
}

#[derive(Debug, Clone)]
struct PendingEntry {
    op: PendingOp,
    last_event_ms: u64,
    moved_from: Option<String>,
}

pub struct DebouncedWatchEngine {
    root: PathBuf,
    canonical_root: PathBuf,
    config: DebouncedWatchConfig,
    scanner: WatchScanner,
    pending: BTreeMap<String, PendingEntry>,
    known_hashes: BTreeMap<String, String>,
    last_reconcile_ms: u64,
    watcher: Option<RecommendedWatcher>,
    rx: Option<Receiver<notify::Result<Event>>>,
}

impl DebouncedWatchEngine {
    pub fn new(root: impl AsRef<Path>, config: DebouncedWatchConfig, now_ms: u64) -> Self {
        let root_path = root.as_ref().to_path_buf();
        let canonical_root =
            std::fs::canonicalize(&root_path).unwrap_or_else(|_| root_path.clone());
        let mut scanner = WatchScanner::new(&root_path, config.watch.clone());
        let initial = scanner.scan_once().unwrap_or_default();
        let mut known_hashes = BTreeMap::new();
        for rel in initial.added.into_iter().chain(initial.changed) {
            if let Ok(hash) = digest_file(&canonical_root, &rel, &config.watch) {
                known_hashes.insert(rel, hash);
            }
        }
        Self {
            root: root_path,
            canonical_root,
            config,
            scanner,
            pending: BTreeMap::new(),
            known_hashes,
            last_reconcile_ms: now_ms,
            watcher: None,
            rx: None,
        }
    }

    pub fn start_os_watcher(&mut self) -> Result<(), String> {
        self.start_os_watcher_with(|| {})
    }

    /// Whether the system reports the changes of this folder.
    pub fn follows_events(&self) -> bool {
        self.watcher.is_some()
    }

    /// Follows the system's own reports and calls `wake` for each that is more than a read.
    pub fn start_os_watcher_with(
        &mut self,
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let report = move |event: notify::Result<Event>| {
            let read_only = event
                .as_ref()
                .is_ok_and(|event| matches!(event.kind, EventKind::Access(_)));
            if !read_only && tx.send(event).is_ok() {
                wake();
            }
        };
        let notify_cfg = NotifyConfig::default().with_poll_interval(Duration::from_millis(500));
        let mut watcher =
            RecommendedWatcher::new(report, notify_cfg).map_err(|err| err.to_string())?;
        let mode = if self.config.watch.recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        watcher
            .watch(&self.canonical_root, mode)
            .map_err(|err| err.to_string())?;
        self.watcher = Some(watcher);
        self.rx = Some(rx);
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn record_change(&mut self, change: RawFsChange, now_ms: u64) {
        match change {
            RawFsChange::Touched(rel) => {
                if self.accepts_relative_path(&rel, true) {
                    let prev_move = self
                        .pending
                        .get(&rel)
                        .and_then(|entry| entry.moved_from.clone());
                    self.pending.insert(
                        rel,
                        PendingEntry {
                            op: PendingOp::Upsert,
                            last_event_ms: now_ms,
                            moved_from: prev_move,
                        },
                    );
                }
            }
            RawFsChange::Removed(rel) => {
                if !self.accepts_relative_path(&rel, false) {
                    return;
                }
                if !self.known_hashes.contains_key(&rel)
                    && self
                        .pending
                        .get(&rel)
                        .is_some_and(|e| e.op == PendingOp::Upsert && e.moved_from.is_none())
                {
                    self.pending.remove(&rel);
                    return;
                }
                self.pending.insert(
                    rel,
                    PendingEntry {
                        op: PendingOp::Remove,
                        last_event_ms: now_ms,
                        moved_from: None,
                    },
                );
            }
            RawFsChange::Moved { from, to } => {
                let from_ok = self.accepts_relative_path(&from, false);
                let to_ok = self.accepts_relative_path(&to, true);
                if from_ok && !to_ok {
                    self.record_change(RawFsChange::Removed(from), now_ms);
                } else if !from_ok && to_ok {
                    self.record_change(RawFsChange::Touched(to), now_ms);
                } else if from_ok && to_ok {
                    self.pending.remove(&from);
                    self.pending.insert(
                        to,
                        PendingEntry {
                            op: PendingOp::Upsert,
                            last_event_ms: now_ms,
                            moved_from: Some(from),
                        },
                    );
                }
            }
        }
    }

    pub fn pump_os_events(&mut self, now_ms: u64) -> usize {
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(Ok(event)) = rx.try_recv() {
                events.push(event);
            }
        }
        let count = events.len();
        for event in events {
            self.ingest_notify_event(&event, now_ms);
        }
        count
    }

    fn ingest_notify_event(&mut self, event: &Event, now_ms: u64) {
        let rels: Vec<String> = event
            .paths
            .iter()
            .filter_map(|p| self.to_relative(p))
            .collect();
        if rels.is_empty() {
            return;
        }
        match event.kind {
            EventKind::Remove(_) => {
                for rel in rels {
                    self.record_change(RawFsChange::Removed(rel), now_ms);
                }
            }
            EventKind::Modify(notify::event::ModifyKind::Name(_)) if rels.len() == 2 => {
                self.record_change(
                    RawFsChange::Moved {
                        from: rels[0].clone(),
                        to: rels[1].clone(),
                    },
                    now_ms,
                );
            }
            EventKind::Create(_) | EventKind::Modify(_) => {
                for rel in rels {
                    if self.canonical_root.join(&rel).exists() {
                        self.record_change(RawFsChange::Touched(rel), now_ms);
                    } else {
                        self.record_change(RawFsChange::Removed(rel), now_ms);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn reconcile_if_due(&mut self, now_ms: u64, force: bool) -> bool {
        if !force
            && now_ms.saturating_sub(self.last_reconcile_ms) < self.config.reconcile_interval_ms
        {
            return false;
        }
        self.last_reconcile_ms = now_ms;
        let ScanDiff {
            added,
            changed,
            removed,
            ..
        } = self.scanner.scan_once().unwrap_or_default();
        let ready_ts = now_ms.saturating_sub(self.config.debounce_window_ms);
        for rel in added.into_iter().chain(changed) {
            self.pending.entry(rel).or_insert(PendingEntry {
                op: PendingOp::Upsert,
                last_event_ms: ready_ts,
                moved_from: None,
            });
        }
        for rel in removed {
            self.pending.entry(rel).or_insert(PendingEntry {
                op: PendingOp::Remove,
                last_event_ms: ready_ts,
                moved_from: None,
            });
        }
        true
    }

    pub fn poll_batch(&mut self, now_ms: u64, force_reconcile: bool) -> WatchBatch {
        self.pump_os_events(now_ms);
        let reconciled = self.reconcile_if_due(now_ms, force_reconcile);

        let ready_keys: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, entry)| {
                now_ms.saturating_sub(entry.last_event_ms) >= self.config.debounce_window_ms
            })
            .take(self.config.max_batch_size.max(1))
            .map(|(k, _)| k.clone())
            .collect();

        let mut raw_upserts: Vec<(String, Option<String>)> = Vec::new();
        let mut raw_removals: BTreeSet<String> = BTreeSet::new();

        for key in ready_keys {
            let Some(entry) = self.pending.remove(&key) else {
                continue;
            };
            let disk_path = self.canonical_root.join(&key);
            match entry.op {
                PendingOp::Upsert => {
                    if disk_path.is_file() {
                        raw_upserts.push((key, entry.moved_from));
                    } else if self.known_hashes.contains_key(&key) {
                        raw_removals.insert(key);
                    }
                }
                PendingOp::Remove => {
                    if disk_path.is_file() {
                        raw_upserts.push((key, None));
                    } else {
                        raw_removals.insert(key);
                    }
                }
            }
        }

        let mut upserts = Vec::new();
        let mut moves = Vec::new();

        for (rel, explicit_from) in raw_upserts {
            let Ok(digest) = digest_file(&self.canonical_root, &rel, &self.config.watch) else {
                continue;
            };
            if let Some(from_rel) = explicit_from {
                raw_removals.remove(&from_rel);
                self.known_hashes.remove(&from_rel);
                self.known_hashes.insert(rel.clone(), digest.clone());
                moves.push(DetectedMove {
                    from: from_rel,
                    to: rel,
                    content_sha256: digest,
                });
                continue;
            }

            let matched_removed = raw_removals
                .iter()
                .find(|rem| self.known_hashes.get(*rem) == Some(&digest))
                .cloned();
            if let Some(from_rel) = matched_removed {
                raw_removals.remove(&from_rel);
                self.known_hashes.remove(&from_rel);
                self.known_hashes.insert(rel.clone(), digest.clone());
                moves.push(DetectedMove {
                    from: from_rel,
                    to: rel,
                    content_sha256: digest,
                });
                continue;
            }

            if self.known_hashes.get(&rel) == Some(&digest) {
                continue;
            }
            self.known_hashes.insert(rel.clone(), digest);
            upserts.push(rel);
        }

        let mut removals = Vec::new();
        for rem in raw_removals {
            self.known_hashes.remove(&rem);
            removals.push(rem);
        }

        if !upserts.is_empty() || !removals.is_empty() || !moves.is_empty() {
            let _ = self.scanner.scan_once();
        }

        WatchBatch {
            upserts,
            removals,
            moves,
            reconciled,
            remaining_queued: self.pending.len(),
        }
    }

    fn to_relative(&self, path: &Path) -> Option<String> {
        let rel = if path.is_absolute() {
            path.strip_prefix(&self.canonical_root)
                .or_else(|_| path.strip_prefix(&self.root))
                .ok()?
        } else {
            path
        };
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        let candidate = self.canonical_root.join(rel);
        match candidate.canonicalize() {
            Ok(target) if target.starts_with(&self.canonical_root) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !candidate.is_symlink() => {}
            _ => return None,
        }
        let normalized = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        }
    }

    fn accepts_relative_path(&self, rel: &str, check_size: bool) -> bool {
        if rel.is_empty() {
            return false;
        }
        let parts: Vec<&str> = rel.split('/').collect();
        if !self.config.watch.recursive && parts.len() > 1 {
            return false;
        }
        for dir in &parts[..parts.len().saturating_sub(1)] {
            if dir.starts_with('.') || self.config.watch.skip_dirs.contains(*dir) {
                return false;
            }
        }
        let file_name = parts.last().copied().unwrap_or("");
        if file_name.starts_with('.') || file_name.ends_with('~') {
            return false;
        }
        let ext = Path::new(file_name)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        if !self.config.watch.extensions.contains(&ext) {
            return false;
        }
        !check_size
            || match crate::watch::watched_file(&self.canonical_root, rel, &self.config.watch) {
                Ok(_) => true,
                Err(error) => error.kind() == std::io::ErrorKind::NotFound,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_burst_edits_caps_batches_detects_moves_and_reconciles_missed_events() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("alpha.md"), "alpha v1").expect("seed alpha");
        std::fs::write(dir.path().join("move_me.md"), "stable body for move").expect("seed move");

        let cfg = DebouncedWatchConfig {
            debounce_window_ms: 200,
            max_batch_size: 2,
            reconcile_interval_ms: 5_000,
            watch: WatchConfig::default(),
        };
        let mut engine = DebouncedWatchEngine::new(dir.path(), cfg, 1_000);

        std::fs::write(dir.path().join("alpha.md"), "alpha v2").expect("v2");
        engine.record_change(RawFsChange::Touched("alpha.md".into()), 1_050);
        std::fs::write(dir.path().join("alpha.md"), "alpha v3").expect("v3");
        engine.record_change(RawFsChange::Touched("alpha.md".into()), 1_120);

        engine.record_change(RawFsChange::Touched("scratch.md".into()), 1_100);
        engine.record_change(RawFsChange::Removed("scratch.md".into()), 1_130);

        let early = engine.poll_batch(1_200, false);
        assert!(early.is_empty());
        assert_eq!(early.remaining_queued, 1);

        let settled = engine.poll_batch(1_350, false);
        assert_eq!(settled.upserts, vec!["alpha.md".to_string()]);
        assert!(settled.removals.is_empty());
        assert_eq!(settled.remaining_queued, 0);

        std::fs::rename(
            dir.path().join("move_me.md"),
            dir.path().join("renamed_target.md"),
        )
        .expect("rename");
        engine.record_change(RawFsChange::Removed("move_me.md".into()), 2_000);
        engine.record_change(RawFsChange::Touched("renamed_target.md".into()), 2_010);

        let moved = engine.poll_batch(2_250, false);
        assert!(moved.upserts.is_empty());
        assert!(moved.removals.is_empty());
        assert_eq!(moved.moves.len(), 1);
        assert_eq!(moved.moves[0].from, "move_me.md");
        assert_eq!(moved.moves[0].to, "renamed_target.md");

        std::fs::write(dir.path().join("missed_one.md"), "one").expect("one");
        std::fs::write(dir.path().join("missed_two.md"), "two").expect("two");
        std::fs::write(dir.path().join("missed_three.md"), "three").expect("three");
        let recon_1 = engine.poll_batch(7_500, false);
        assert!(recon_1.reconciled);
        assert_eq!(recon_1.upserts.len(), 2);
        assert_eq!(recon_1.remaining_queued, 1);

        let recon_2 = engine.poll_batch(7_600, false);
        assert_eq!(recon_2.upserts.len(), 1);
        assert_eq!(recon_2.remaining_queued, 0);
    }

    #[test]
    fn a_change_wakes_the_follower_and_reading_does_not() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("alpha.md"), "alpha").expect("seed");
        let mut engine =
            DebouncedWatchEngine::new(dir.path(), DebouncedWatchConfig::default(), 1_000);
        let (woken, wakes) = mpsc::channel();
        if engine
            .start_os_watcher_with(move || {
                let _ = woken.send(());
            })
            .is_err()
        {
            assert!(!engine.follows_events());
            return;
        }
        assert!(engine.follows_events());
        while wakes.recv_timeout(Duration::from_millis(500)).is_ok() {}
        std::fs::read(dir.path().join("alpha.md")).expect("read");
        assert!(wakes.recv_timeout(Duration::from_millis(500)).is_err());
        std::fs::write(dir.path().join("alpha.md"), "alpha v2").expect("write");
        assert!(wakes.recv_timeout(Duration::from_secs(10)).is_ok());
    }
}

#[test]
fn ignored_moves_and_replacements_are_not_hashed_or_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = WatchConfig {
        max_file_bytes: 5,
        ..Default::default()
    };
    std::fs::create_dir(root.join("excluded")).unwrap();
    std::fs::write(root.join(".latticeignore"), "excluded/").unwrap();
    std::fs::write(root.join("excluded/file.md"), "small").unwrap();
    std::fs::write(root.join("big.md"), "larger").unwrap();
    for path in ["excluded/file.md", "big.md", "../file.md"] {
        assert!(digest_file(root, path, &cfg).is_err());
        assert!(crate::watch::read_watched(root, path, &cfg).is_err());
    }
    #[cfg(unix)]
    {
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link.md")).unwrap();
        assert!(digest_file(root, "link.md", &cfg).is_err());
        assert!(crate::watch::read_watched(root, "link.md", &cfg).is_err());
        use notify::event::{CreateKind, ModifyKind, RenameMode};
        let mut engine = DebouncedWatchEngine::new(
            root,
            DebouncedWatchConfig {
                watch: cfg,
                debounce_window_ms: 1,
                ..Default::default()
            },
            0,
        );
        for path in ["link.md", "excluded/file.md", "big.md"] {
            let created = Event::new(EventKind::Create(CreateKind::File)).add_path(root.join(path));
            let moved = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(root.join("old.md"))
                .add_path(root.join(path));
            engine.ingest_notify_event(&created, 1);
            engine.ingest_notify_event(&moved, 2);
            let batch = engine.poll_batch(5, false);
            assert!(batch.upserts.is_empty() && batch.moves.is_empty());
            assert!(!engine.known_hashes.contains_key(path));
        }
    }
}

#[test]
fn a_file_that_grows_after_the_event_is_not_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let watch = WatchConfig {
        max_file_bytes: 5,
        ..Default::default()
    };
    let mut engine = DebouncedWatchEngine::new(
        root,
        DebouncedWatchConfig {
            watch: watch.clone(),
            debounce_window_ms: 1,
            ..Default::default()
        },
        0,
    );
    let path = "arrived.md";
    std::fs::write(root.join(path), "small").unwrap();
    engine.record_change(RawFsChange::Touched(path.into()), 1);
    assert_eq!(engine.poll_batch(4, false).upserts, [path]);
    std::fs::write(root.join(path), "now too large").unwrap();
    assert!(crate::watch::read_watched(root, path, &watch).is_err());
}
