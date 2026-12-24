//! Answers where code is used and what a change affects, from a symbol graph that is kept up
//! to date file by file.

use lattice_text::legacy::readable_text;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use lattice_code_grammar::graph::{CodeGraph, Location, SymbolId};
use lattice_code_grammar::impact::{analyze, Impact, PlannedRun, Runner};
use lattice_code_grammar::links::{DocumentLinks, SymbolKey};
use lattice_code_grammar::resolve::Resolver;
use lattice_code_grammar::{diff, CodeLanguage};
use serde_json::{json, Map, Value};

use super::native_readonly::{git_read, str_arg};
use super::safe_io::safe_read_bytes;
use super::sandbox::{ToolError, Workspace, MAX_FILE_BYTES};

const MAX_FILES: usize = 40_000;
const MAX_ROOTS: usize = 4;
const MAX_DEFINITIONS: usize = 20;
const MAX_LISTED: usize = 60;
const SKIPPED: [&str; 11] = [
    ".cache",
    ".git",
    ".next",
    ".pytest_cache",
    ".venv",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "target",
    "venv",
];

/// The graphs of the folders that were asked about last.
#[derive(Debug, Default)]
pub struct CodeIndex {
    roots: Mutex<Vec<(PathBuf, Arc<Mutex<Indexed>>)>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, Default)]
struct Indexed {
    graph: CodeGraph,
    links: DocumentLinks,
    stamps: BTreeMap<PathBuf, Stamp>,
    documents: BTreeMap<PathBuf, String>,
}

struct Found {
    path: PathBuf,
    repo: PathBuf,
    stamp: Stamp,
}

/// How much of a folder the graph holds.
#[derive(Debug, Default, Clone, Copy)]
struct Refresh {
    read: usize,
    unreadable: usize,
    truncated: bool,
}

fn is_document(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "md")
}

fn is_manifest(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        ["Cargo.toml", "package.json", "pyproject.toml", "go.mod"]
            .iter()
            .any(|known| name == *known)
    })
}

fn is_wanted(path: &Path) -> bool {
    is_document(path)
        || is_manifest(path)
        || path
            .to_str()
            .and_then(CodeLanguage::from_path)
            .is_some_and(|language| language != CodeLanguage::Json)
}

/// Lists the files below `root` with the repository each one belongs to.
fn list(root: &Path) -> (Vec<Found>, bool) {
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), root.to_path_buf())];
    while let Some((folder, repo)) = pending.pop() {
        let repo = if folder.join(".git").exists() {
            folder.clone()
        } else {
            repo
        };
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                if !SKIPPED.iter().any(|name| entry.file_name() == *name) {
                    pending.push((path, repo.clone()));
                }
            } else if meta.is_file() && meta.len() <= MAX_FILE_BYTES && is_wanted(&path) {
                if found.len() == MAX_FILES {
                    return (found, true);
                }
                found.push(Found {
                    path,
                    repo: repo.clone(),
                    stamp: Stamp {
                        size: meta.len(),
                        modified: meta.modified().ok(),
                    },
                });
            }
        }
    }
    (found, false)
}

fn slashed(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// The name of a repository: its folder inside the workspace, or `.` for the workspace itself.
fn repo_name(root: &Path, repo: &Path) -> String {
    let name = repo.strip_prefix(root).map(slashed).unwrap_or_default();
    if name.is_empty() {
        ".".into()
    } else {
        name
    }
}

fn place(root: &Path, found: &Found) -> (String, String) {
    let path = found.path.strip_prefix(&found.repo).map(slashed);
    (repo_name(root, &found.repo), path.unwrap_or_default())
}

impl Indexed {
    /// Reads only the files that changed since the last call.
    fn refresh(&mut self, workspace: &Workspace) -> Refresh {
        let root = workspace.root();
        let (files, truncated) = list(root);
        let mut outcome = Refresh {
            truncated,
            ..Refresh::default()
        };
        let present: BTreeSet<&PathBuf> = files.iter().map(|file| &file.path).collect();
        let gone: Vec<PathBuf> = self
            .stamps
            .keys()
            .filter(|path| !present.contains(path))
            .cloned()
            .collect();
        let mut changed = !gone.is_empty();
        for path in gone {
            self.forget(root, &path);
        }
        for file in &files {
            if self.stamps.get(&file.path) == Some(&file.stamp) {
                continue;
            }
            let text = safe_read_bytes(workspace, &file.path, MAX_FILE_BYTES)
                .ok()
                .and_then(|bytes| readable_text(&bytes));
            let Some(text) = text else {
                outcome.unreadable += 1;
                self.forget(root, &file.path);
                continue;
            };
            changed = true;
            outcome.read += 1;
            if is_document(&file.path) {
                self.documents.insert(file.path.clone(), text);
            } else {
                let (repo, path) = place(root, file);
                self.graph.upsert(&repo, &path, &text);
            }
            self.stamps.insert(file.path.clone(), file.stamp.clone());
        }
        if changed {
            for (path, text) in &self.documents {
                let name = path.strip_prefix(root).map(slashed).unwrap_or_default();
                self.links.update(&self.graph, &name, text);
            }
        }
        outcome
    }

    fn forget(&mut self, root: &Path, path: &Path) {
        self.stamps.remove(path);
        if self.documents.remove(path).is_some() {
            let name = path.strip_prefix(root).map(slashed).unwrap_or_default();
            self.links.remove(&name);
        }
        for repo in path
            .ancestors()
            .skip(1)
            .take_while(|folder| folder.starts_with(root))
        {
            let inside = path.strip_prefix(repo).map(slashed).unwrap_or_default();
            self.graph.remove(&repo_name(root, repo), &inside);
        }
    }
}

impl CodeIndex {
    fn of(&self, root: &Path) -> Arc<Mutex<Indexed>> {
        let mut roots = self.roots.lock().unwrap_or_else(PoisonError::into_inner);
        let index = match roots.iter().position(|(known, _)| known == root) {
            Some(position) => roots.remove(position).1,
            None => Arc::default(),
        };
        roots.insert(0, (root.to_path_buf(), Arc::clone(&index)));
        roots.truncate(MAX_ROOTS);
        index
    }

    fn with<T>(&self, workspace: &Workspace, ask: impl FnOnce(&Indexed) -> T) -> (T, Refresh) {
        let index = self.of(workspace.root());
        let mut index = index.lock().unwrap_or_else(PoisonError::into_inner);
        let refresh = index.refresh(workspace);
        (ask(&index), refresh)
    }

    /// Where a name is defined, who uses it, what it calls and which documents name it.
    pub fn usages(
        &self,
        workspace: &Workspace,
        args: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let name = str_arg(args, "name", "");
        let name = name.trim();
        if name.is_empty() {
            return Err(ToolError::tool("code_usages needs args.name."));
        }
        let (answer, refresh) = self.with(workspace, |index| definitions(index, name));
        Ok(with_coverage(answer, refresh))
    }

    /// What the uncommitted changes of a repository can affect.
    fn impact(
        &self,
        workspace: &Workspace,
        repo: &Repository,
        diff_text: &str,
        new_files: &[String],
    ) -> Result<Value, ToolError> {
        let read = |path: &str| {
            let bytes = safe_read_bytes(workspace, &repo.folder.join(path), MAX_FILE_BYTES).ok()?;
            readable_text(&bytes)
        };
        let mut changes = diff::changes(diff_text, read)
            .map_err(|error| ToolError::tool(format!("the changes could not be read: {error}")))?;
        changes.extend(new_files.iter().map(|path| diff::Change {
            old_path: None,
            new_path: Some(path.clone()),
            before: None,
            after: read(path),
        }));
        let name = repo_name(workspace.root(), &repo.folder);
        let (answer, refresh) = self.with(workspace, |index| {
            report(&index.graph, &analyze(&index.graph, &name, &changes))
        });
        let mut answer = with_coverage(answer, refresh);
        if !repo.whole {
            answer["incomplete"] = json!("the repository is larger than this workspace");
        }
        if answer.get("incomplete").is_some() || refresh.unreadable > 0 {
            answer["run_every_test"] = json!(true);
        }
        answer["changed_files"] = json!(changes.iter().map(diff::Change::path).collect::<Vec<_>>());
        Ok(answer)
    }
}

struct Repository {
    folder: PathBuf,
    /// The workspace holds all of it.
    whole: bool,
}

/// The repository around the folder that `cwd` names.
fn repository(workspace: &Workspace, args: &Map<String, Value>) -> Result<Repository, ToolError> {
    let folder = workspace.resolve(&str_arg(args, "cwd", "."))?;
    if !folder.is_dir() {
        return Err(ToolError::tool("Working directory does not exist."));
    }
    let root = workspace.root();
    let top = folder
        .ancestors()
        .take_while(|above| above.starts_with(root))
        .find(|above| above.join(".git").exists());
    Ok(Repository {
        folder: top.unwrap_or(root).to_path_buf(),
        whole: top.is_some(),
    })
}

fn with_coverage(mut answer: Value, refresh: Refresh) -> Value {
    if refresh.truncated {
        answer["incomplete"] = json!(format!("only the first {MAX_FILES} files were indexed"));
    }
    if refresh.unreadable > 0 {
        answer["unreadable_files"] = json!(refresh.unreadable);
    }
    answer["files_read"] = json!(refresh.read);
    answer
}

fn at(location: &Location) -> Value {
    json!({
        "repo": location.repo,
        "path": location.path,
        "line": location.start_line,
        "end_line": location.end_line,
        "symbol": location.qualified_name,
    })
}

fn listed(items: Vec<Value>) -> Value {
    let total = items.len();
    json!({"total": total, "items": items.into_iter().take(MAX_LISTED).collect::<Vec<_>>()})
}

fn definition(index: &Indexed, resolver: &mut Resolver<'_>, id: SymbolId) -> Option<Value> {
    let mut found = at(&index.graph.location(id)?);
    let (calls, mentions): (Vec<_>, Vec<_>) = resolver
        .usages(id)
        .into_iter()
        .partition(|usage| usage.is_call);
    let show = |usages: Vec<lattice_code_grammar::resolve::Usage>| {
        let items = usages.into_iter().filter_map(|usage| {
            let from = index.graph.location(usage.from)?;
            Some(json!({
                "repo": from.repo,
                "path": from.path,
                "line": usage.line,
                "in": from.qualified_name,
                "certain": usage.exact,
            }))
        });
        listed(items.collect())
    };
    found["callers"] = show(calls);
    found["other_uses"] = show(mentions);
    let callees = resolver.callees(id).into_iter().filter_map(|target| {
        let mut to = at(&index.graph.location(target.symbol)?);
        to["certain"] = json!(target.exact);
        Some(to)
    });
    found["calls"] = listed(callees.collect());
    if let Some(key) = SymbolKey::of(&index.graph, id) {
        found["documents"] = json!(index.links.documents_for(&key).collect::<Vec<_>>());
    }
    Some(found)
}

fn definitions(index: &Indexed, name: &str) -> Value {
    let short = name.rsplit(['.', ':', '#']).next().unwrap_or(name);
    let mut ids = index.graph.symbols_named(short);
    if short != name {
        let wanted: Vec<&str> = name
            .split(['.', ':', '#'])
            .filter(|part| !part.is_empty())
            .collect();
        ids.retain(|id| {
            index.graph.location(*id).is_some_and(|location| {
                let parts: Vec<&str> = location
                    .qualified_name
                    .split(['.', ':', '#'])
                    .filter(|part| !part.is_empty())
                    .collect();
                parts.ends_with(&wanted)
            })
        });
    }
    let mut resolver = index.graph.resolver();
    let found: Vec<Value> = ids
        .iter()
        .take(MAX_DEFINITIONS)
        .filter_map(|id| definition(index, &mut resolver, *id))
        .collect();
    json!({"name": name, "definitions_total": ids.len(), "definitions": found})
}

fn command(run: &PlannedRun) -> Value {
    let runner = match run.runner {
        Runner::Cargo | Runner::CargoDoc => "cargo",
        Runner::Pytest => "pytest",
        Runner::Go => "go",
        Runner::Script => "script",
        Runner::Other => "other",
    };
    json!({"runner": runner, "repo": run.repo, "arguments": run.arguments})
}

fn report(graph: &CodeGraph, impact: &Impact) -> Value {
    let affected = impact.affected.iter().map(|item| {
        let mut entry = at(&item.location);
        entry["distance"] = json!(item.distance);
        entry["certain"] = json!(item.exact);
        if let Some(cause) = item.cause.and_then(|id| graph.location(id)) {
            entry["because_of"] = json!(cause.qualified_name);
        }
        entry
    });
    let api = impact.public_api().map(|item| at(&item.location));
    json!({
        "run_every_test": impact.must_run_all(),
        "reasons": impact
            .uncertain
            .iter()
            .map(|(reason, path)| json!({"reason": format!("{reason:?}"), "path": path}))
            .collect::<Vec<_>>(),
        "tests": impact.plan().iter().map(command).collect::<Vec<_>>(),
        "affected": listed(affected.collect()),
        "public_api": listed(api.collect()),
        "without_effect": impact.ignored,
    })
}

/// Runs one of the code tools.
pub(super) async fn run(
    index: &Arc<CodeIndex>,
    workspace: &Workspace,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let (index, owned, place) = (Arc::clone(index), args.clone(), workspace.clone());
    let work: Box<dyn FnOnce() -> Result<Value, ToolError> + Send> = if tool == "code_impact" {
        let repo = repository(workspace, args)?;
        let shown = git_read::changes(workspace, &repo.folder).await?;
        let new_files = git_read::untracked(workspace, &repo.folder).await?;
        Box::new(move || index.impact(&place, &repo, &shown, &new_files))
    } else {
        Box::new(move || index.usages(&place, &owned))
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|join| ToolError::tool(format!("the code index stopped: {join}")))?
}

#[cfg(test)]
mod tests;
