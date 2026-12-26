//! Finding and deleting everything of an erased workspace in the files of a data folder.

use std::collections::BTreeSet;
use std::fmt::Display;
use std::path::{Path, PathBuf};

use lattice_base::store::erase::{
    can_name_a_workspace, erase_documents, erase_rows, gather, rows_left, without_trace, Marks,
};
use lattice_base::store::tables::{state_files, GRAPH_DB};
use lattice_base::store::{open_read_only, open_read_write, sealed, CoreError};
use lattice_vault::files;
use serde_json::Value;

/// Folders of the application's own copies of the databases.
const DATABASE_COPIES: &[&str] = &["backups", "sidecar_backups"];
/// Folders with one file for each run, project or snapshot.
const RECORDS: &[&str] = &[
    state_files::PROJECT_SESSIONS,
    state_files::WORKSPACE_SNAPSHOTS,
    "rust_agent_runs",
    "snapshots",
    "trajectories",
];
/// What the application computes again.
const DERIVED: &[&str] = &["ann", "device_files"];
const SPATIAL_EXPORTS: &str = "spatial_exports";

/// One pass over a data folder. What goes wrong is kept, and the rest is still done.
pub struct Sweep<'a> {
    root: &'a Path,
    pub marks: Marks,
    pub problems: Vec<String>,
}

fn is_gone(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

fn below(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

/// Every file below `folder`, or nothing when there is no such folder.
fn files_in(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if is_gone(&error) => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    Ok(found)
}

fn delete(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if !is_gone(&error) => Err(error),
        _ => Ok(()),
    }
}

fn delete_folder(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if !is_gone(&error) => Err(error),
        _ => Ok(()),
    }
}

/// The databases in use, the application's copies of them left out.
fn live_databases(root: &Path) -> Result<Vec<PathBuf>, CoreError> {
    let copies: Vec<PathBuf> = DATABASE_COPIES.iter().map(|name| root.join(name)).collect();
    let mut found = sealed::databases(root)?;
    found.retain(|path| !copies.iter().any(|folder| path.starts_with(folder)));
    Ok(found)
}

/// How many rows of `workspace` the databases in use still have.
pub fn left(root: &Path, workspace: &str) -> Result<usize, CoreError> {
    let mut left = 0;
    for path in live_databases(root)? {
        left += rows_left(&open_read_only(&path)?, workspace)?;
    }
    Ok(left)
}

/// The copies of the data that the application or a person put into the data folder.
pub fn copies(root: &Path) -> std::io::Result<Vec<String>> {
    let mut found = Vec::new();
    for folder in DATABASE_COPIES
        .iter()
        .chain(&[state_files::WORKSPACE_EXPORTS])
    {
        let files = files_in(&root.join(folder))?;
        found.extend(files.iter().map(|path| below(root, path)));
    }
    Ok(found)
}

pub fn delete_copies(root: &Path) -> std::io::Result<()> {
    for name in copies(root)? {
        delete(&root.join(name))?;
    }
    Ok(())
}

impl<'a> Sweep<'a> {
    pub fn new(root: &'a Path, marks: Marks) -> Self {
        Self {
            root,
            marks,
            problems: Vec::new(),
        }
    }

    pub fn root(&self) -> &'a Path {
        self.root
    }

    pub fn attempt<T, E: Display>(&mut self, what: &str, outcome: Result<T, E>) -> Option<T> {
        outcome
            .map_err(|error| self.problems.push(format!("{what}: {error}")))
            .ok()
    }

    /// Learns what belongs to the workspace, before the rows that name it go.
    pub fn gather(&mut self) {
        for path in self.live() {
            let mut marks = self.marks.clone();
            let found =
                open_read_only(&path).and_then(|conn| gather(&conn, &mut marks).map(|()| marks));
            if let Some(marks) = self.attempt(&below(self.root, &path), found) {
                self.marks = marks;
            }
        }
    }

    fn live(&mut self) -> Vec<PathBuf> {
        let found = live_databases(self.root);
        self.attempt("databases", found).unwrap_or_default()
    }

    /// Deletes the rows of the workspace, except in the graph, which has a way of its own.
    pub fn databases(&mut self, keep: &[&str]) {
        for path in self.live() {
            if path.file_name().is_some_and(|name| name == GRAPH_DB) {
                continue;
            }
            let workspace = &self.marks.workspace;
            let gone = open_read_write(&path).and_then(|mut conn| {
                if rows_left(&conn, workspace)? == 0 {
                    return Ok(0);
                }
                without_trace(&mut conn, |conn| {
                    let txn = conn.transaction()?;
                    let gone = erase_rows(&txn, workspace, keep)?;
                    txn.commit()?;
                    Ok(gone)
                })
            });
            self.attempt(&below(self.root, &path), gone);
        }
    }

    /// Takes the workspace out of the documents that databases and files hold as a whole. Run it
    /// only while the application is not in use, because it keeps some of them in memory.
    pub fn documents(&mut self) {
        for path in self.live() {
            let marks = &self.marks;
            let gone = open_read_write(&path)
                .and_then(|mut conn| without_trace(&mut conn, |conn| erase_documents(conn, marks)));
            self.attempt(&below(self.root, &path), gone);
        }
        let found = std::fs::read_dir(self.root).and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<std::io::Result<Vec<PathBuf>>>()
        });
        for path in self.attempt("data folder", found).unwrap_or_default() {
            let name = below(self.root, &path);
            let is_document = path.is_file()
                && name.contains(".json")
                && files::holds_content(Path::new(&name))
                && name != state_files::ERASURES
                && can_name_a_workspace(&name);
            if is_document {
                let pruned = self.prune(&path);
                self.attempt(&name, pruned);
            }
        }
    }

    /// Rewrites a document without what belongs to the workspace.
    fn prune(&self, path: &Path) -> std::io::Result<()> {
        let text = files::read_to_string(path)?;
        let Ok(mut document) = serde_json::from_str::<Value>(&text) else {
            return Ok(());
        };
        if self.marks.prune(&mut document) == 0 {
            return Ok(());
        }
        let text = serde_json::to_string_pretty(&document)?;
        files::replace(path, &files::to_store(path, text.as_bytes())?)
    }

    /// Deletes the files that belong to the workspace, and takes it out of the others.
    pub fn records(&mut self) {
        for folder in RECORDS {
            let found = files_in(&self.root.join(folder));
            for path in self.attempt(folder, found).unwrap_or_default() {
                let done = self.record(&path);
                self.attempt(&below(self.root, &path), done);
            }
        }
    }

    fn record(&self, path: &Path) -> std::io::Result<()> {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let text = files::read_to_string(path)?;
        let own = |text: &str| {
            serde_json::from_str::<Value>(text).is_ok_and(|value| self.marks.own(&value))
        };
        if self.marks.keyed(&stem) || own(&text) || text.lines().any(own) {
            delete(path)?;
            let export = format!("{stem}.zip");
            return delete(&self.root.join(state_files::WORKSPACE_EXPORTS).join(export));
        }
        self.prune(path)
    }

    /// Deletes finished pictures of the graph that no job names any more.
    pub fn spatial_exports(&mut self) {
        let folder = self.root.join(SPATIAL_EXPORTS);
        if !folder.exists() {
            return;
        }
        let kept = open_read_only(&self.root.join(GRAPH_DB)).and_then(|conn| {
            if !conn.table_exists(None, "spatial_export_jobs")? {
                return Ok(BTreeSet::new());
            }
            let mut jobs = conn.prepare("SELECT id FROM spatial_export_jobs")?;
            let kept = jobs
                .query_map([], |row| row.get(0))?
                .collect::<Result<BTreeSet<String>, _>>()?;
            Ok(kept)
        });
        let Some(kept) = self.attempt(SPATIAL_EXPORTS, kept) else {
            return;
        };
        let Ok(jobs) = std::fs::read_dir(&folder) else {
            return;
        };
        for job in jobs.flatten() {
            if !kept.contains(&*job.file_name().to_string_lossy()) {
                let path = job.path();
                let gone = if path.is_dir() {
                    delete_folder(&path)
                } else {
                    delete(&path)
                };
                self.attempt(SPATIAL_EXPORTS, gone);
            }
        }
    }

    pub fn memories(&mut self) {
        let gone = lattice_harness::memory::erase::erase(self.root, &self.marks);
        self.attempt("memories", gone);
    }

    /// Deletes what is computed from all workspaces together. The application makes it again.
    pub fn derived(&mut self) {
        for folder in DERIVED {
            let gone = delete_folder(&self.root.join(folder));
            self.attempt(folder, gone);
        }
    }
}
