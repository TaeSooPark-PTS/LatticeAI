//! Undoes a restore that was cut off, so the graph, its side databases and its files stay together.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use lattice_base::store::tables::state_files;
use serde::{Deserialize, Serialize};

use super::archive_sidecars::Replacement;

const JOURNAL: &str = "restore_in_progress.json";
const LOCK: &str = "restore.lock";

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    stage: String,
    graph: Option<PathBuf>,
    blobs: Blobs,
    sidecars: Vec<Sidecar>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Blobs {
    /// The whole folder is replaced, and the earlier one waits at `previous`.
    Replaced { existed: bool, previous: PathBuf },
    /// Only these files are added.
    Added(Vec<PathBuf>),
}

#[derive(Debug, Serialize, Deserialize)]
struct Sidecar {
    file: PathBuf,
    backup: Option<PathBuf>,
}

#[derive(Clone, Copy)]
pub(super) enum BlobPlan<'a> {
    Replace(&'a Path),
    Add(&'a [String]),
}

/// Keeps every other process from restoring or recovering the same folder until it is dropped.
pub(super) struct Turn {
    _lock: File,
}

/// The written plan of a restore. While it exists, the next start undoes the restore.
pub(super) struct Recorded {
    path: PathBuf,
}

pub(super) fn turn(data_dir: &Path) -> Result<Turn, String> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join(LOCK))
        .map_err(|err| err.to_string())?;
    file.try_lock()
        .map_err(|_| "Another restore of this folder is still running.".to_string())?;
    Ok(Turn { _lock: file })
}

fn within(data_dir: &Path, path: &Path) -> Result<PathBuf, String> {
    path.strip_prefix(data_dir)
        .map(Path::to_path_buf)
        .map_err(|_| format!("{} is outside the data folder", path.display()))
}

/// Writes down how to undo a restore before anything is replaced.
pub(super) fn record(
    data_dir: &Path,
    stage: &Path,
    graph: Option<&Path>,
    blobs: BlobPlan<'_>,
    sidecars: &[Replacement<'_>],
) -> Result<Recorded, String> {
    if data_dir
        .join(JOURNAL)
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("An earlier restore must be recovered first.".into());
    }
    for copy in graph
        .into_iter()
        .chain(sidecars.iter().filter_map(Replacement::backup))
    {
        File::options()
            .read(true)
            .write(true)
            .open(copy)
            .and_then(|file| file.sync_all())
            .map_err(|err| err.to_string())?;
    }
    let journal = Journal {
        stage: within(data_dir, stage)?.to_string_lossy().into_owned(),
        graph: graph.map(|path| within(data_dir, path)).transpose()?,
        blobs: match blobs {
            BlobPlan::Replace(previous) => Blobs::Replaced {
                existed: data_dir.join(state_files::KNOWLEDGE_GRAPH_BLOBS).is_dir(),
                previous: within(data_dir, previous)?,
            },
            BlobPlan::Add(names) => Blobs::Added(names.iter().map(PathBuf::from).collect()),
        },
        sidecars: sidecars
            .iter()
            .map(|entry| {
                Ok(Sidecar {
                    file: within(data_dir, entry.live())?,
                    backup: entry
                        .backup()
                        .map(|path| within(data_dir, path))
                        .transpose()?,
                })
            })
            .collect::<Result<_, String>>()?,
    };
    let path = data_dir.join(JOURNAL);
    let text = serde_json::to_string_pretty(&journal).map_err(|err| err.to_string())?;
    lattice_auth::atomic::try_write_text(&path, &text).map_err(|err| err.to_string())?;
    Ok(Recorded { path })
}

impl Recorded {
    pub(super) fn rollback(&self, data_dir: &Path) -> Result<(), String> {
        let text =
            lattice_vault::files::read_to_string(&self.path).map_err(|err| err.to_string())?;
        let journal = serde_json::from_str(&text).map_err(|err| err.to_string())?;
        undo_databases(data_dir, &journal)
    }

    /// Ends the restore. Until this succeeds the next start undoes it.
    pub(super) fn finish(&self) -> Result<(), String> {
        fs::remove_file(&self.path).map_err(|err| err.to_string())
    }
}

/// Puts a data folder back to what it was before a restore that never finished. Run it before
/// any store of the folder opens. Answers whether there was such a restore.
pub fn undo_interrupted_restore(data_dir: &Path) -> Result<bool, String> {
    let path = data_dir.join(JOURNAL);
    if !path.exists() {
        return Ok(false);
    }
    let _turn = turn(data_dir)?;
    let text = match lattice_vault::files::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.to_string()),
    };
    let journal: Journal = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    if !inside(data_dir, Path::new(&journal.stage))?.is_dir() {
        let aside = data_dir.join(format!(
            "restore_not_undone-{}.json",
            super::bounded_io::unique_stamp()
        ));
        fs::rename(&path, &aside).map_err(|err| err.to_string())?;
        tracing::error!(
            plan = %aside.display(),
            "a restore was cut off and the copies to undo it are gone, so the data may be mixed"
        );
        return Ok(false);
    }
    undo(data_dir, &journal)?;
    fs::remove_file(&path).map_err(|err| err.to_string())?;
    if let Err(error) = fs::remove_dir_all(inside(data_dir, Path::new(&journal.stage))?) {
        tracing::warn!(%error, "what an interrupted restore had prepared could not be removed");
    }
    Ok(true)
}

fn inside(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    let plain = relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if plain && relative.components().next().is_some() {
        Ok(root.join(relative))
    } else {
        Err(format!("{} is not a plain path", relative.display()))
    }
}

fn undo_databases(data_dir: &Path, journal: &Journal) -> Result<(), String> {
    let graph = data_dir.join(lattice_base::paths::DB_FILE_NAME);
    put_back(
        &graph,
        journal
            .graph
            .as_deref()
            .map(|path| inside(data_dir, path))
            .transpose()?,
    )?;
    for entry in &journal.sidecars {
        let backup = entry
            .backup
            .as_deref()
            .map(|path| inside(data_dir, path))
            .transpose()?;
        put_back(&inside(data_dir, &entry.file)?, backup)?;
    }
    Ok(())
}

fn undo(data_dir: &Path, journal: &Journal) -> Result<(), String> {
    undo_databases(data_dir, journal)?;
    let live = data_dir.join(state_files::KNOWLEDGE_GRAPH_BLOBS);
    match &journal.blobs {
        Blobs::Replaced { existed, previous } => {
            let previous = inside(data_dir, previous)?;
            if previous.is_dir() {
                gone(fs::remove_dir_all(&live))?;
                fs::rename(&previous, &live).map_err(|err| err.to_string())?;
            } else if !existed {
                gone(fs::remove_dir_all(&live))?;
            }
        }
        Blobs::Added(names) => {
            for name in names {
                gone(fs::remove_file(inside(&live, name)?))?;
            }
        }
    }
    Ok(())
}

fn put_back(live: &Path, backup: Option<PathBuf>) -> Result<(), String> {
    if let Some(backup) = backup {
        return lattice_base::store::restore_database(&backup, live)
            .map_err(|err| format!("{}: {err}", live.display()));
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = live.as_os_str().to_owned();
        name.push(suffix);
        gone(fs::remove_file(PathBuf::from(name)))?;
    }
    Ok(())
}

fn gone(removed: std::io::Result<()>) -> Result<(), String> {
    match removed {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::archive_sidecars::{prepare, StagedSidecar};
    use super::*;

    fn write_version(path: &Path, version: i64) {
        rusqlite::Connection::open(path)
            .unwrap()
            .execute_batch(&format!("PRAGMA user_version={version}"))
            .unwrap();
    }

    fn version(path: &Path) -> i64 {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_restore_cut_off_after_any_step_is_undone() {
        for steps in 0..=5 {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let graph = root.join(lattice_base::paths::DB_FILE_NAME);
            let blobs = root.join(state_files::KNOWLEDGE_GRAPH_BLOBS);
            write_version(&graph, 1);
            write_version(&root.join("old.sqlite"), 1);
            fs::create_dir(&blobs).unwrap();
            fs::write(blobs.join("a"), "before").unwrap();

            let stage = root.join("stage");
            fs::create_dir(&stage).unwrap();
            let old_graph = stage.join("pre-restore.sqlite");
            fs::copy(&graph, &old_graph).unwrap();
            let staged: Vec<StagedSidecar> = ["old.sqlite", "new.sqlite"]
                .into_iter()
                .map(|name| {
                    let path = stage.join(format!("incoming-{name}"));
                    write_version(&path, 2);
                    StagedSidecar::new(name, path)
                })
                .collect();
            let plan = prepare(root, &staged).unwrap();
            let previous = stage.join("previous");
            let recorded = record(
                root,
                &stage,
                Some(&old_graph),
                BlobPlan::Replace(&previous),
                &plan,
            )
            .unwrap();

            let work: [&dyn Fn(); 5] = [
                &|| fs::rename(&blobs, &previous).unwrap(),
                &|| {
                    fs::create_dir(&blobs).unwrap();
                    fs::write(blobs.join("a"), "after").unwrap();
                },
                &|| write_version(&graph, 2),
                &|| write_version(&root.join("old.sqlite"), 2),
                &|| write_version(&root.join("new.sqlite"), 2),
            ];
            for step in &work[..steps] {
                step();
            }

            if steps == 4 {
                let blocked = root.join("new.sqlite");
                fs::create_dir(&blocked).unwrap();
                assert!(recorded.rollback(root).is_err());
                assert!(undo_interrupted_restore(root).is_err());
                assert!(root.join(JOURNAL).exists() && old_graph.is_file());
                assert!(record(
                    root,
                    &stage,
                    Some(&old_graph),
                    BlobPlan::Replace(&previous),
                    &plan
                )
                .is_err());
                fs::remove_dir(blocked).unwrap();
            }
            assert!(undo_interrupted_restore(root).unwrap(), "{steps}");
            assert_eq!(version(&graph), 1, "{steps}");
            assert_eq!(version(&root.join("old.sqlite")), 1, "{steps}");
            assert!(!root.join("new.sqlite").exists(), "{steps}");
            assert_eq!(fs::read_to_string(blobs.join("a")).unwrap(), "before");
            assert!(!stage.exists());
            assert!(recorded.finish().is_err(), "the plan is gone");
            assert!(!undo_interrupted_restore(root).unwrap());
        }
    }

    #[test]
    fn a_finished_restore_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let graph = root.join(lattice_base::paths::DB_FILE_NAME);
        let stage = root.join("stage");
        fs::create_dir(&stage).unwrap();
        let recorded = record(root, &stage, None, BlobPlan::Add(&[]), &[]).unwrap();
        write_version(&graph, 2);
        recorded.finish().unwrap();
        assert!(!undo_interrupted_restore(root).unwrap());
        assert_eq!(version(&graph), 2);
    }

    #[test]
    fn added_files_go_and_the_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let blobs = root.join(state_files::KNOWLEDGE_GRAPH_BLOBS);
        let stage = root.join("stage");
        fs::create_dir(&stage).unwrap();
        fs::create_dir(&blobs).unwrap();
        fs::write(blobs.join("kept"), "kept").unwrap();
        let added = ["new".to_string(), "never-added".to_string()];
        record(root, &stage, None, BlobPlan::Add(&added), &[]).unwrap();
        fs::write(blobs.join("new"), "new").unwrap();
        assert!(undo_interrupted_restore(root).unwrap());
        assert!(blobs.join("kept").exists());
        assert!(!blobs.join("new").exists());
    }

    #[test]
    fn a_running_restore_and_a_plan_that_leads_outside_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let stage = root.join("stage");
        fs::create_dir(&stage).unwrap();
        record(root, &stage, None, BlobPlan::Add(&[]), &[]).unwrap();
        let running = turn(root).unwrap();
        assert!(undo_interrupted_restore(root).is_err());
        drop(running);
        let plan = r#"{"stage":"../elsewhere","graph":null,"blobs":{"added":[]},"sidecars":[]}"#;
        fs::write(root.join(JOURNAL), plan).unwrap();
        assert!(undo_interrupted_restore(root).is_err());
        assert!(root.join(JOURNAL).exists());
    }
}
