//! An incremental symbol graph over any number of repositories.
//!
//! The graph stores the facts of each file and an index from names to the places that define or
//! use them. Replacing a file touches only the entries of that file, so the cost of an update
//! follows the size of the change. Edges between files are decided when they are asked for, by
//! a [`Resolver`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::manifest::{Ecosystem, Manifest};
use crate::modules::import_key;
use crate::resolve::Resolver;
use crate::symbols::{extract, FileFacts, Import, Reference, Symbol, SymbolKind};
use crate::CodeLanguage;

/// Identifies a symbol until its file is replaced or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolId {
    pub(crate) file: u32,
    pub(crate) index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Slot {
    pub file: u32,
    pub index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Update {
    /// The content is what the graph already holds. Nothing was parsed.
    Unchanged,
    Indexed,
    /// Indexed, but the source has syntax errors.
    Partial,
    /// Not a source file or manifest the graph understands.
    Skipped,
}

#[derive(Debug)]
pub(crate) struct FileEntry {
    pub repo: String,
    pub path: String,
    pub digest: u64,
    pub facts: Option<FileFacts>,
}

/// Where a symbol is defined.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub repo: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub qualified_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PackageEdge {
    pub repo: String,
    pub from: String,
    pub to: String,
    /// The target package is part of the graph and not an external dependency.
    pub indexed: bool,
}

#[derive(Debug, Default)]
pub struct CodeGraph {
    next: u32,
    pub(crate) files: BTreeMap<u32, FileEntry>,
    paths: HashMap<String, HashMap<String, u32>>,
    pub(crate) definitions: HashMap<String, BTreeSet<SymbolId>>,
    pub(crate) references: HashMap<String, BTreeSet<Slot>>,
    pub(crate) assets: HashMap<String, BTreeSet<SymbolId>>,
    pub(crate) importers: HashMap<String, BTreeSet<Slot>>,
    /// Manifests by repository and directory.
    pub(crate) manifests: BTreeMap<(String, String), Manifest>,
}

pub(crate) fn digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

/// The part of a path or string literal that names the file.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn slots<T>(items: &[T]) -> impl Iterator<Item = (u32, &T)> {
    (0u32..).zip(items)
}

fn detach<T: Ord>(index: &mut HashMap<String, BTreeSet<T>>, key: &str, value: &T) {
    if let Some(entries) = index.get_mut(key) {
        entries.remove(value);
        if entries.is_empty() {
            index.remove(key);
        }
    }
}

/// Whether other code can name the symbol.
fn is_indexed(symbol: &Symbol) -> bool {
    !matches!(
        symbol.kind,
        SymbolKind::Module | SymbolKind::Namespace | SymbolKind::Impl
    )
}

impl CodeGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces one file. `path` is relative to the repository and uses `/`.
    pub fn upsert(&mut self, repo: &str, path: &str, text: &str) -> Update {
        let digest = digest(text);
        if let Some(entry) = self.entry(repo, path) {
            if entry.digest == digest {
                return Update::Unchanged;
            }
        }
        let manifest = Manifest::parse(path, text);
        let facts =
            CodeLanguage::from_path(path).and_then(|language| extract(language, path, text));
        self.remove(repo, path);
        let outcome = match (&facts, &manifest) {
            (Some(facts), _) if facts.partial => Update::Partial,
            (None, None) => Update::Skipped,
            _ => Update::Indexed,
        };
        if let Some(manifest) = manifest {
            self.manifests
                .insert((repo.into(), directory(path).into()), manifest);
        }
        let file = self.next;
        self.next += 1;
        if let Some(facts) = &facts {
            self.attach(file, facts);
        }
        self.paths
            .entry(repo.to_string())
            .or_default()
            .insert(path.to_string(), file);
        self.files.insert(
            file,
            FileEntry {
                repo: repo.to_string(),
                path: path.to_string(),
                digest,
                facts,
            },
        );
        outcome
    }

    /// Forgets one file. Returns whether the graph held it.
    pub fn remove(&mut self, repo: &str, path: &str) -> bool {
        let Some(file) = self
            .paths
            .get_mut(repo)
            .and_then(|paths| paths.remove(path))
        else {
            return false;
        };
        if Ecosystem::from_path(path).is_some() {
            self.manifests
                .remove(&(repo.to_string(), directory(path).to_string()));
        }
        if let Some(facts) = self.files.remove(&file).and_then(|entry| entry.facts) {
            self.detach(file, &facts);
        }
        true
    }

    fn attach(&mut self, file: u32, facts: &FileFacts) {
        for (index, symbol) in slots(&facts.symbols).filter(|(_, symbol)| is_indexed(symbol)) {
            for name in symbol.names() {
                self.definitions
                    .entry(name.to_string())
                    .or_default()
                    .insert(SymbolId { file, index });
            }
        }
        for (index, reference) in slots(&facts.references) {
            self.references
                .entry(reference.name.clone())
                .or_default()
                .insert(Slot { file, index });
        }
        for (asset, index) in &facts.assets {
            self.assets
                .entry(file_name(asset).to_string())
                .or_default()
                .insert(SymbolId {
                    file,
                    index: *index,
                });
        }
        for (index, import) in slots(&facts.imports) {
            for key in import_key(import) {
                self.importers
                    .entry(key)
                    .or_default()
                    .insert(Slot { file, index });
            }
        }
    }

    fn detach(&mut self, file: u32, facts: &FileFacts) {
        for (index, symbol) in slots(&facts.symbols) {
            for name in symbol.names() {
                detach(&mut self.definitions, name, &SymbolId { file, index });
            }
        }
        for (index, reference) in slots(&facts.references) {
            detach(&mut self.references, &reference.name, &Slot { file, index });
        }
        for (asset, index) in &facts.assets {
            let index = *index;
            detach(
                &mut self.assets,
                file_name(asset),
                &SymbolId { file, index },
            );
        }
        for (index, import) in slots(&facts.imports) {
            for key in import_key(import) {
                detach(&mut self.importers, &key, &Slot { file, index });
            }
        }
    }

    pub(crate) fn file_id(&self, repo: &str, path: &str) -> Option<u32> {
        self.paths.get(repo)?.get(path).copied()
    }

    pub(crate) fn entry(&self, repo: &str, path: &str) -> Option<&FileEntry> {
        self.files.get(&self.file_id(repo, path)?)
    }

    pub(crate) fn facts_of(&self, file: u32) -> Option<&FileFacts> {
        self.files.get(&file)?.facts.as_ref()
    }

    pub(crate) fn reference(&self, slot: Slot) -> Option<&Reference> {
        self.facts_of(slot.file)?
            .references
            .get(slot.index as usize)
    }

    pub(crate) fn import(&self, slot: Slot) -> Option<&Import> {
        self.facts_of(slot.file)?.imports.get(slot.index as usize)
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// The facts of an indexed source file.
    pub fn facts(&self, repo: &str, path: &str) -> Option<&FileFacts> {
        self.entry(repo, path)?.facts.as_ref()
    }

    pub fn symbol(&self, id: SymbolId) -> Option<&Symbol> {
        self.facts_of(id.file)?.symbols.get(id.index as usize)
    }

    pub fn location(&self, id: SymbolId) -> Option<Location> {
        let entry = self.files.get(&id.file)?;
        let facts = entry.facts.as_ref()?;
        let symbol = facts.symbols.get(id.index as usize)?;
        Some(Location {
            repo: entry.repo.clone(),
            path: entry.path.clone(),
            start_line: symbol.start_line,
            end_line: symbol.end_line,
            qualified_name: facts.qualified_name(id.index),
        })
    }

    /// Every definition of a name in every repository.
    pub fn symbols_named(&self, name: &str) -> Vec<SymbolId> {
        self.definitions
            .get(name)
            .map(|ids| ids.iter().copied().collect())
            .unwrap_or_default()
    }

    /// The innermost symbol on a one-based line of a file.
    pub fn symbol_at(&self, repo: &str, path: &str, line: u32) -> Option<SymbolId> {
        let file = self.file_id(repo, path)?;
        let index = self.facts_of(file)?.symbol_at(line)?;
        Some(SymbolId { file, index })
    }

    /// Starts a series of queries. Results are cached until the resolver is dropped.
    pub fn resolver(&self) -> Resolver<'_> {
        Resolver::new(self)
    }

    /// Dependencies declared by the manifests of every indexed repository.
    pub fn package_dependencies(&self) -> Vec<PackageEdge> {
        let known: BTreeSet<(Ecosystem, &str)> = self
            .manifests
            .values()
            .filter_map(|manifest| Some((manifest.ecosystem, manifest.name.as_deref()?)))
            .collect();
        let mut edges = Vec::new();
        for ((repo, _), manifest) in &self.manifests {
            let Some(from) = &manifest.name else { continue };
            for (alias, package) in &manifest.dependencies {
                let to = self.inherited_name(repo, alias, package);
                edges.push(PackageEdge {
                    repo: repo.clone(),
                    from: from.clone(),
                    to: to.to_string(),
                    indexed: known.contains(&(manifest.ecosystem, to)),
                });
            }
        }
        edges.sort();
        edges.dedup();
        edges
    }

    /// Applies a rename that a Cargo workspace root gives to an inherited dependency.
    pub(crate) fn inherited_name<'a>(
        &'a self,
        repo: &str,
        alias: &str,
        package: &'a str,
    ) -> &'a str {
        if alias != package {
            return package;
        }
        self.manifests
            .iter()
            .filter(|((owner, _), _)| owner == repo)
            .find_map(|(_, manifest)| manifest.workspace_dependencies.get(alias))
            .map_or(package, String::as_str)
    }
}

#[cfg(test)]
mod tests;
