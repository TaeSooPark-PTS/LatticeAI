use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use lattice_harness_api::retrieval::{CodeGraph, RepoMap, RepoMapRequest, SymbolRef};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::code_lang::{graph_language, parse_source, ParsedFile};
use crate::repo_map::render_repo_map;

const MAX_FILE_BYTES: u64 = 1_048_576;
const MAX_FILES: usize = 20_000;
const SKIPPED_DIRS: [&str; 4] = ["target", "node_modules", "__pycache__", "venv"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoIndex {
    pub files: BTreeMap<String, ParsedFile>,
    names: BTreeMap<String, Vec<(String, usize)>>,
}

fn rel_string(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn io_error(path: &Path, error: std::io::Error) -> HarnessError {
    if error.kind() == std::io::ErrorKind::NotFound {
        HarnessError::not_found(format!("code root {}", path.display()))
    } else {
        HarnessError::Storage {
            detail: format!("{}: {error}", path.display()),
        }
    }
}

fn collect_files(root: &Path) -> HarnessResult<Vec<String>> {
    let meta = std::fs::metadata(root).map_err(|error| io_error(root, error))?;
    if !meta.is_dir() {
        return Err(HarnessError::not_found(format!(
            "code root directory {}",
            root.display()
        )));
    }
    let mut out = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());
        let mut subdirs = Vec::new();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                if !SKIPPED_DIRS.contains(&name.as_str()) {
                    subdirs.push(path);
                }
            } else if file_type.is_file() && graph_language(&name).is_some() {
                let small = entry
                    .metadata()
                    .map(|meta| meta.len() <= MAX_FILE_BYTES)
                    .unwrap_or(false);
                if small {
                    if let Ok(relative) = path.strip_prefix(root) {
                        out.push(rel_string(relative));
                    }
                }
            }
        }
        pending.extend(subdirs.into_iter().rev());
    }
    out.sort();
    out.truncate(MAX_FILES);
    Ok(out)
}

fn parse_file(root: &Path, rel: &str) -> Option<ParsedFile> {
    graph_language(rel)?;
    let full = root.join(rel);
    let meta = std::fs::symlink_metadata(&full).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(&full).ok()?;
    parse_source(rel, &text)
}

impl RepoIndex {
    pub fn build(root: &Path) -> HarnessResult<Self> {
        let mut index = Self::default();
        for rel in collect_files(root)? {
            if let Some(parsed) = parse_file(root, &rel) {
                index.files.insert(rel, parsed);
            }
        }
        index.rebuild_names();
        Ok(index)
    }

    fn rebuild_names(&mut self) {
        self.names.clear();
        for (file, parsed) in &self.files {
            for (position, symbol) in parsed.definitions.iter().enumerate() {
                self.names
                    .entry(symbol.name.clone())
                    .or_default()
                    .push((file.clone(), position));
            }
        }
    }

    pub fn refresh(&mut self, root: &Path, changed: &[String]) -> usize {
        let mut touched = 0;
        for rel in changed {
            let parsed = parse_file(root, rel);
            let previous = match parsed {
                Some(parsed) => self.files.insert(rel.clone(), parsed),
                None => self.files.remove(rel),
            };
            if previous.is_some() || self.files.contains_key(rel) {
                touched += 1;
            }
        }
        self.rebuild_names();
        touched
    }

    pub fn symbol(&self, file: &str, position: usize) -> Option<&SymbolRef> {
        self.files.get(file)?.definitions.get(position)
    }

    pub fn definitions_named(&self, name: &str) -> Vec<SymbolRef> {
        self.names
            .get(name)
            .map(|found| {
                found
                    .iter()
                    .filter_map(|(file, position)| self.symbol(file, *position).cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn resolve(&self, from_file: &str, name: &str) -> Vec<(String, usize)> {
        let Some(found) = self.names.get(name) else {
            return Vec::new();
        };
        let local: Vec<(String, usize)> = found
            .iter()
            .filter(|(file, _)| file == from_file)
            .cloned()
            .collect();
        if local.is_empty() {
            found.clone()
        } else {
            local
        }
    }

    pub fn reference_counts(&self) -> BTreeMap<String, u64> {
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        for (file, parsed) in &self.files {
            for call in &parsed.calls {
                for (target, _) in self.resolve(file, &call.callee) {
                    if target != *file {
                        counts.entry(target).and_modify(|n| *n += 1).or_insert(1);
                    }
                }
            }
        }
        counts
    }

    pub fn locate(&self, symbol: &SymbolRef) -> Option<(String, usize)> {
        let parsed = self.files.get(&symbol.file)?;
        let exact = parsed
            .definitions
            .iter()
            .position(|d| d.name == symbol.name && d.line == symbol.line);
        let position = exact.or_else(|| {
            parsed
                .definitions
                .iter()
                .position(|d| d.name == symbol.name)
        })?;
        Some((symbol.file.clone(), position))
    }

    pub fn callers_of(&self, symbol: &SymbolRef) -> HarnessResult<Vec<SymbolRef>> {
        let (file, position) = self.locate(symbol).ok_or_else(|| {
            HarnessError::not_found(format!("symbol {} in {}", symbol.name, symbol.file))
        })?;
        let mut found: BTreeSet<(String, usize)> = BTreeSet::new();
        for (caller_file, parsed) in &self.files {
            for call in &parsed.calls {
                let Some(caller) = call.caller else {
                    continue;
                };
                if call.callee != symbol.name {
                    continue;
                }
                if self
                    .resolve(caller_file, &call.callee)
                    .iter()
                    .any(|(f, p)| *f == file && *p == position)
                {
                    found.insert((caller_file.clone(), caller));
                }
            }
        }
        Ok(self.materialize(found))
    }

    pub fn callees_of(&self, symbol: &SymbolRef) -> HarnessResult<Vec<SymbolRef>> {
        let (file, position) = self.locate(symbol).ok_or_else(|| {
            HarnessError::not_found(format!("symbol {} in {}", symbol.name, symbol.file))
        })?;
        let mut found: BTreeSet<(String, usize)> = BTreeSet::new();
        if let Some(parsed) = self.files.get(&file) {
            for call in parsed
                .calls
                .iter()
                .filter(|call| call.caller == Some(position))
            {
                found.extend(self.resolve(&file, &call.callee));
            }
        }
        Ok(self.materialize(found))
    }

    fn materialize(&self, found: BTreeSet<(String, usize)>) -> Vec<SymbolRef> {
        let mut out: Vec<SymbolRef> = found
            .into_iter()
            .filter_map(|(file, position)| self.symbol(&file, position).cloned())
            .collect();
        out.sort_by(|a, b| {
            a.file
                .cmp(&b.file)
                .then(a.line.cmp(&b.line))
                .then(a.name.cmp(&b.name))
        });
        out
    }
}

pub struct TreeSitterCodeGraph {
    root: PathBuf,
    indexes: Mutex<BTreeMap<PathBuf, Arc<RepoIndex>>>,
}

impl TreeSitterCodeGraph {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            indexes: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn cached(&self, root: &Path) -> HarnessResult<Option<Arc<RepoIndex>>> {
        let guard = self
            .indexes
            .lock()
            .map_err(|_| HarnessError::internal("code graph index poisoned"))?;
        Ok(guard.get(root).cloned())
    }

    fn store(&self, root: PathBuf, index: Arc<RepoIndex>) -> HarnessResult<()> {
        let mut guard = self
            .indexes
            .lock()
            .map_err(|_| HarnessError::internal("code graph index poisoned"))?;
        guard.insert(root, index);
        Ok(())
    }

    pub async fn index_for(&self, root: &Path) -> HarnessResult<Arc<RepoIndex>> {
        if let Some(found) = self.cached(root)? {
            return Ok(found);
        }
        let owned = root.to_path_buf();
        let built = lattice_base::resource::tasks::spawn_cpu(
            "rag.code_graph",
            lattice_base::resource::WorkClass::current_or(
                lattice_base::resource::WorkClass::Background,
            ),
            move || RepoIndex::build(&owned),
        )
        .await
        .map_err(|error| HarnessError::internal(format!("code index worker failed: {error}")))??;
        let built = Arc::new(built);
        self.store(root.to_path_buf(), built.clone())?;
        Ok(built)
    }

    fn request_root(&self, raw: &str) -> PathBuf {
        if raw.trim().is_empty() {
            self.root.clone()
        } else {
            PathBuf::from(raw)
        }
    }
}

pub fn normalize_relative(root: &Path, raw: &str) -> HarnessResult<String> {
    let path = Path::new(raw.trim());
    let relative = if path.is_absolute() {
        path.strip_prefix(root).map_err(|_| {
            HarnessError::invalid(format!(
                "{raw} is outside the indexed root {}",
                root.display()
            ))
        })?
    } else {
        path
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => {
                return Err(HarnessError::invalid(format!(
                    "{raw} escapes the indexed root"
                )))
            }
        }
    }
    if parts.is_empty() {
        return Err(HarnessError::invalid("empty path"));
    }
    Ok(parts.join("/"))
}

impl CodeGraph for TreeSitterCodeGraph {
    fn repo_map<'a>(&'a self, request: RepoMapRequest) -> BoxFuture<'a, HarnessResult<RepoMap>> {
        Box::pin(async move {
            let root = self.request_root(&request.root);
            let index = self.index_for(&root).await?;
            Ok(render_repo_map(&index, &root, &request))
        })
    }

    fn definitions<'a>(&'a self, name: &'a str) -> BoxFuture<'a, HarnessResult<Vec<SymbolRef>>> {
        Box::pin(async move {
            let index = self.index_for(&self.root).await?;
            Ok(index.definitions_named(name.trim()))
        })
    }

    fn callers<'a>(
        &'a self,
        symbol: &'a SymbolRef,
    ) -> BoxFuture<'a, HarnessResult<Vec<SymbolRef>>> {
        Box::pin(async move { self.index_for(&self.root).await?.callers_of(symbol) })
    }

    fn callees<'a>(
        &'a self,
        symbol: &'a SymbolRef,
    ) -> BoxFuture<'a, HarnessResult<Vec<SymbolRef>>> {
        Box::pin(async move { self.index_for(&self.root).await?.callees_of(symbol) })
    }

    fn reindex<'a>(&'a self, changed_files: Vec<String>) -> BoxFuture<'a, HarnessResult<usize>> {
        Box::pin(async move {
            let root = self.root.clone();
            let Some(current) = self.cached(&root)? else {
                let index = self.index_for(&root).await?;
                return Ok(index.files.len());
            };
            let changed = changed_files
                .iter()
                .map(|raw| normalize_relative(&root, raw))
                .collect::<HarnessResult<Vec<String>>>()?;
            let mut next = (*current).clone();
            let worker_root = root.clone();
            let (next, touched) = lattice_base::resource::tasks::spawn_cpu(
                "rag.code_graph",
                lattice_base::resource::WorkClass::current_or(
                    lattice_base::resource::WorkClass::Background,
                ),
                move || {
                    let touched = next.refresh(&worker_root, &changed);
                    (next, touched)
                },
            )
            .await
            .map_err(|error| {
                HarnessError::internal(format!("code index worker failed: {error}"))
            })?;
            self.store(root, Arc::new(next))?;
            Ok(touched)
        })
    }
}
