//! Decides which definitions a reference may mean.
//!
//! There is no type inference. A reference is bound to the definitions its scope, imports and
//! owner single out, and to every definition of the name when nothing singles one out. The
//! second kind is reported as not exact. Missing a possible target is the worse mistake here,
//! because change impact is computed from these edges.

mod rust;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::graph::{CodeGraph, Location, Slot, SymbolId};
use crate::manifest::Ecosystem;
use crate::modules::{file_keys, is_script, loads, rust_import_paths, same_family};
use crate::reach::Reach;
use crate::symbols::{
    Access, FileFacts, Import, ImportKind, Reference, ReferenceKind, Symbol, SymbolKind,
};
use crate::CodeLanguage;

/// A definition a reference may mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Target {
    pub symbol: SymbolId,
    /// The scope, an import or the named owner singled this definition out.
    pub exact: bool,
}

/// One use of a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Usage {
    /// The symbol that contains the reference.
    pub from: SymbolId,
    pub line: u32,
    pub is_call: bool,
    pub exact: bool,
}

/// The result of following a name to its definition.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Jump {
    pub location: Location,
    pub exact: bool,
}

type Dependents = Rc<HashMap<SymbolId, Vec<Usage>>>;

struct Package {
    repo: String,
    directory: String,
    ecosystem: Ecosystem,
    name: String,
    dependencies: Vec<String>,
}

pub struct Resolver<'g> {
    pub(crate) graph: &'g CodeGraph,
    packages: Vec<Package>,
    package_of: HashMap<u32, Option<usize>>,
    reachable: HashMap<usize, Rc<BTreeSet<usize>>>,
    module_paths: HashMap<u32, Option<Rc<[String]>>>,
    dependents: HashMap<String, Dependents>,
    reach: Option<Rc<Reach<'g>>>,
    modules: Option<BTreeSet<String>>,
    module_files: HashMap<String, Vec<u32>>,
    declared: Option<HashMap<u32, (u32, String)>>,
}

struct Site<'g> {
    file: u32,
    path: &'g str,
    facts: &'g FileFacts,
    reference: &'g Reference,
    import: Option<&'g Import>,
}

struct Candidate<'g> {
    id: SymbolId,
    symbol: &'g Symbol,
}

impl<'g> Resolver<'g> {
    pub(crate) fn new(graph: &'g CodeGraph) -> Self {
        let packages = graph
            .manifests
            .iter()
            .filter_map(|((repo, directory), manifest)| {
                Some(Package {
                    repo: repo.clone(),
                    directory: directory.clone(),
                    ecosystem: manifest.ecosystem,
                    name: manifest.name.clone()?,
                    dependencies: manifest
                        .dependencies
                        .iter()
                        .map(|(alias, package)| {
                            graph.inherited_name(repo, alias, package).to_string()
                        })
                        .collect(),
                })
            })
            .collect();
        Self {
            graph,
            packages,
            package_of: HashMap::new(),
            reachable: HashMap::new(),
            module_paths: HashMap::new(),
            dependents: HashMap::new(),
            reach: None,
            modules: None,
            module_files: HashMap::new(),
            declared: None,
        }
    }

    fn package(&mut self, file: u32) -> Option<usize> {
        if let Some(found) = self.package_of.get(&file) {
            return *found;
        }
        let entry = self.graph.files.get(&file)?;
        let language = entry.facts.as_ref()?.language;
        let found = self
            .packages
            .iter()
            .enumerate()
            .filter(|(_, package)| {
                package.repo == entry.repo
                    && package.ecosystem.covers(language)
                    && (package.directory.is_empty()
                        || entry
                            .path
                            .strip_prefix(&package.directory)
                            .is_some_and(|rest| rest.starts_with('/')))
            })
            .max_by_key(|(_, package)| package.directory.len())
            .map(|(index, _)| index);
        self.package_of.insert(file, found);
        found
    }

    pub(crate) fn package_name(&mut self, file: u32) -> Option<&str> {
        let package = self.package(file)?;
        self.packages
            .get(package)
            .map(|package| package.name.as_str())
    }

    fn reachable(&mut self, start: usize) -> Rc<BTreeSet<usize>> {
        if let Some(found) = self.reachable.get(&start) {
            return Rc::clone(found);
        }
        let mut found = BTreeSet::from([start]);
        let mut pending = vec![start];
        while let Some(at) = pending.pop() {
            let Some(package) = self.packages.get(at) else {
                continue;
            };
            for (index, candidate) in self.packages.iter().enumerate() {
                if candidate.ecosystem == package.ecosystem
                    && package.dependencies.contains(&candidate.name)
                    && found.insert(index)
                {
                    pending.push(index);
                }
            }
        }
        let found = Rc::new(found);
        self.reachable.insert(start, Rc::clone(&found));
        found
    }

    /// Whether the manifests let code in `from` use code in `to`.
    ///
    /// Only Cargo and Go refuse undeclared dependencies, so other languages always pass.
    pub(crate) fn can_use(&mut self, from: u32, to: u32) -> bool {
        if from == to {
            return true;
        }
        let strict = self
            .graph
            .facts_of(from)
            .is_some_and(|facts| matches!(facts.language, CodeLanguage::Rust | CodeLanguage::Go));
        if !strict {
            return true;
        }
        match (self.package(from), self.package(to)) {
            (Some(from), Some(to)) => self.reachable(from).contains(&to),
            _ => true,
        }
    }

    fn imported_from(&mut self, site: &Site<'g>, import: &Import, target: SymbolId) -> bool {
        if site.facts.language == CodeLanguage::Rust {
            let Some(own) = self.rust_path(site.file) else {
                return false;
            };
            let Some(scope) = self.rust_scope(target) else {
                return false;
            };
            return rust_import_paths(&own, &import.module).contains(&scope);
        }
        self.graph
            .files
            .get(&target.file)
            .is_some_and(|entry| loads(site.facts.language, site.path, import, &entry.path))
    }

    fn site(&self, slot: Slot) -> Option<Site<'g>> {
        let graph: &'g CodeGraph = self.graph;
        let entry = graph.files.get(&slot.file)?;
        let facts = entry.facts.as_ref()?;
        let reference = facts.references.get(slot.index as usize)?;
        Some(Site {
            file: slot.file,
            path: &entry.path,
            facts,
            reference,
            import: reference
                .import
                .and_then(|index| facts.imports.get(index as usize)),
        })
    }

    pub(crate) fn bind(&mut self, slot: Slot) -> Vec<Target> {
        let Some(site) = self.site(slot) else {
            return Vec::new();
        };
        let graph = self.graph;
        let Some(ids) = graph.definitions.get(&site.reference.name) else {
            return Vec::new();
        };
        let mut candidates = Vec::new();
        for id in ids.iter().copied() {
            let Some(facts) = graph.facts_of(id.file) else {
                continue;
            };
            let Some(symbol) = facts.symbols.get(id.index as usize) else {
                continue;
            };
            if same_family(site.facts.language, facts.language)
                && admits(&site, symbol, id.file)
                && self.can_use(site.file, id.file)
            {
                candidates.push(Candidate { id, symbol });
            }
        }
        let exact = match site.reference.access {
            Access::Bare => match self.bare(&site, &candidates) {
                Some(exact) => exact,
                None => return Vec::new(),
            },
            Access::Path | Access::Dot => match self.received(&site, &mut candidates) {
                Some(found) => found,
                None => self.owned(&site, &mut candidates),
            },
        };
        if exact.is_empty() {
            let loose = |candidate: Candidate<'_>| Target {
                symbol: candidate.id,
                exact: false,
            };
            return candidates.into_iter().map(loose).collect();
        }
        exact
            .into_iter()
            .map(|symbol| Target {
                symbol,
                exact: true,
            })
            .collect()
    }

    /// The definitions a bare name selects. `None` means it cannot leave the file.
    fn bare(&mut self, site: &Site<'g>, candidates: &[Candidate<'g>]) -> Option<Vec<SymbolId>> {
        let local = candidates
            .iter()
            .filter(|candidate| candidate.id.file == site.file)
            .map(|candidate| candidate.id);
        if let Some(import) = site.import {
            let mut found = Vec::new();
            for candidate in candidates {
                if self.imported_from(site, import, candidate.id) {
                    found.push(candidate.id);
                }
            }
            if found.is_empty() {
                let unknown_default = import.name.as_deref() == Some("default");
                return (!unknown_default).then_some(found);
            }
            found.extend(local);
            found.sort();
            found.dedup();
            return Some(found);
        }
        let local: Vec<SymbolId> = local.collect();
        if site.facts.language == CodeLanguage::Rust && local.is_empty() {
            let is_macro = site.reference.kind == ReferenceKind::Macro;
            let visible = is_macro || self.is_in_scope(site.file, &site.reference.name);
            return visible.then_some(local);
        }
        let lenient = site.reference.kind != ReferenceKind::Mention
            || matches!(
                site.facts.language,
                CodeLanguage::Go | CodeLanguage::Java | CodeLanguage::Cpp
            )
            || site
                .facts
                .imports
                .iter()
                .any(|import| import.kind == ImportKind::Glob);
        let inherits = matches!(site.facts.language, CodeLanguage::Java | CodeLanguage::Cpp);
        if inherits {
            return Some(Vec::new());
        }
        (lenient || !local.is_empty()).then_some(local)
    }

    /// The definitions that belong to the named owner.
    fn owned(&mut self, site: &Site<'g>, candidates: &mut Vec<Candidate<'g>>) -> Vec<SymbolId> {
        let Some(owner) = site.reference.qualifier.as_deref() else {
            return Vec::new();
        };
        let rust = site.facts.language == CodeLanguage::Rust;
        let owner = match owner {
            "self" | "Self" | "this" | "super" | "cls" if !rust => return Vec::new(),
            "self" | "Self" => {
                let from = site.facts.symbols.get(site.reference.from as usize);
                match from.and_then(|symbol| symbol.container.as_deref()) {
                    Some(container) => container,
                    None => return Vec::new(),
                }
            }
            owner => owner,
        };
        let mut found: Vec<SymbolId> = candidates
            .iter()
            .filter(|candidate| {
                candidate.symbol.container.as_deref() == Some(owner)
                    || candidate.symbol.implements.as_deref() == Some(owner)
            })
            .map(|candidate| candidate.id)
            .collect();
        if let (true, false, Some(import)) = (found.is_empty(), rust, site.import) {
            for candidate in candidates.iter() {
                if self.imported_from(site, import, candidate.id) {
                    found.push(candidate.id);
                }
            }
        }
        if found.is_empty() && rust && site.reference.access == Access::Path {
            found = self.rust_owned(site, owner, candidates);
        }
        found
    }

    /// Every use of the definitions of one name, by definition.
    pub(crate) fn dependents(&mut self, name: &str) -> Dependents {
        if let Some(found) = self.dependents.get(name) {
            return Rc::clone(found);
        }
        let mut found: HashMap<SymbolId, Vec<Usage>> = HashMap::new();
        let graph = self.graph;
        for slot in graph.references.get(name).into_iter().flatten() {
            let Some(reference) = graph.reference(*slot) else {
                continue;
            };
            let from = SymbolId {
                file: slot.file,
                index: reference.from,
            };
            let guarded = reference.access != Access::Bare
                && graph
                    .facts_of(slot.file)
                    .is_some_and(|facts| facts.language == CodeLanguage::Rust);
            for target in self.bind(*slot) {
                if guarded && !target.exact && !self.can_hold(from, target.symbol) {
                    continue;
                }
                if target.symbol != from {
                    found.entry(target.symbol).or_default().push(Usage {
                        from,
                        line: reference.line,
                        is_call: reference.kind != ReferenceKind::Mention,
                        exact: target.exact,
                    });
                }
            }
        }
        let found = Rc::new(found);
        self.dependents.insert(name.to_string(), Rc::clone(&found));
        found
    }

    /// Every use of a symbol, under any of its names.
    pub fn usages(&mut self, id: SymbolId) -> Vec<Usage> {
        let Some(symbol) = self.graph.symbol(id) else {
            return Vec::new();
        };
        let mut usages: Vec<Usage> = Vec::new();
        for name in symbol.names() {
            let dependents = self.dependents(name);
            usages.extend(dependents.get(&id).into_iter().flatten());
        }
        usages.sort();
        usages.dedup();
        usages
    }

    /// The uses of a symbol that call it.
    pub fn callers(&mut self, id: SymbolId) -> Vec<Usage> {
        let mut usages = self.usages(id);
        usages.retain(|usage| usage.is_call);
        usages
    }

    /// The definitions a symbol calls.
    pub fn callees(&mut self, id: SymbolId) -> Vec<Target> {
        let Some(facts) = self.graph.facts_of(id.file) else {
            return Vec::new();
        };
        let mut found = BTreeMap::new();
        for (index, reference) in (0u32..).zip(&facts.references) {
            if reference.from != id.index || reference.kind == ReferenceKind::Mention {
                continue;
            }
            let slot = Slot {
                file: id.file,
                index,
            };
            for target in self.bind(slot) {
                *found.entry(target.symbol).or_insert(false) |= target.exact;
            }
        }
        found
            .into_iter()
            .map(|(symbol, exact)| Target { symbol, exact })
            .collect()
    }

    /// Follows a name written on a one-based line to its definitions in any repository.
    ///
    /// Exact definitions come first.
    pub fn jump(&mut self, repo: &str, path: &str, line: u32, name: &str) -> Vec<Jump> {
        let graph = self.graph;
        let Some(file) = graph.file_id(repo, path) else {
            return Vec::new();
        };
        let Some(facts) = graph.facts_of(file) else {
            return Vec::new();
        };
        let written = |reference: &Reference| {
            reference.name == name
                || reference
                    .import
                    .and_then(|index| facts.imports.get(index as usize))
                    .is_some_and(|import| {
                        reference.access == Access::Bare && import.local.as_deref() == Some(name)
                    })
        };
        let enclosing = facts.symbol_at(line).unwrap_or(0);
        let matching: Vec<(u32, &Reference)> = (0u32..)
            .zip(&facts.references)
            .filter(|(_, reference)| written(reference))
            .collect();
        let mut slots: Vec<u32> = matching
            .iter()
            .filter(|(_, reference)| reference.line == line)
            .map(|(index, _)| *index)
            .collect();
        if slots.is_empty() {
            slots = matching
                .iter()
                .filter(|(_, reference)| reference.from == enclosing)
                .map(|(index, _)| *index)
                .collect();
        }
        let mut found: BTreeMap<SymbolId, bool> = BTreeMap::new();
        for index in slots {
            for target in self.bind(Slot { file, index }) {
                *found.entry(target.symbol).or_insert(false) |= target.exact;
            }
        }
        let mut jumps: Vec<Jump> = found
            .into_iter()
            .filter_map(|(symbol, exact)| {
                Some(Jump {
                    location: graph.location(symbol)?,
                    exact,
                })
            })
            .collect();
        jumps.sort_by(|a, b| {
            b.exact
                .cmp(&a.exact)
                .then_with(|| a.location.cmp(&b.location))
        });
        jumps
    }

    /// Imports that load a file, with whether they load it while running.
    pub(crate) fn importers(&mut self, file: u32) -> Vec<(SymbolId, ImportKind)> {
        let graph = self.graph;
        let Some(entry) = graph.files.get(&file) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for key in file_keys(&entry.path) {
            for slot in graph.importers.get(&key).into_iter().flatten() {
                let (Some(importer), Some(import)) =
                    (graph.files.get(&slot.file), graph.import(*slot))
                else {
                    continue;
                };
                let Some(facts) = &importer.facts else {
                    continue;
                };
                if slot.file != file && loads(facts.language, &importer.path, import, &entry.path) {
                    let from = SymbolId {
                        file: slot.file,
                        index: import.from,
                    };
                    found.push((from, import.kind));
                }
            }
        }
        found.sort_by_key(|(symbol, _)| *symbol);
        found.dedup();
        found
    }
}

/// Whether the language allows this form of reference to mean this kind of symbol.
fn admits(site: &Site<'_>, symbol: &Symbol, file: u32) -> bool {
    let reference = site.reference;
    let language = site.facts.language;
    let hidden = symbol.test_only
        && file != site.file
        && !site
            .facts
            .symbols
            .get(reference.from as usize)
            .is_some_and(|from| from.test_only);
    if hidden {
        return false;
    }
    if symbol.kind == SymbolKind::Generated {
        return true;
    }
    if language == CodeLanguage::Rust {
        let is_macro = symbol.kind == SymbolKind::Macro;
        if (reference.kind == ReferenceKind::Macro) != is_macro {
            return false;
        }
        return match reference.access {
            Access::Bare => !symbol.kind.is_member(),
            Access::Path => true,
            Access::Dot => {
                symbol.kind == SymbolKind::Method
                    && !symbol.associated
                    && reference.kind == ReferenceKind::Call
            }
        };
    }
    if matches!(language, CodeLanguage::Java | CodeLanguage::Cpp) {
        return true;
    }
    if reference.access == Access::Bare {
        let fixture = language == CodeLanguage::Python && file == site.file;
        return !symbol.kind.is_member() || fixture;
    }
    if symbol.kind.is_member() {
        return !(language == CodeLanguage::Go && site.import.is_some());
    }
    let through_module = site.import.is_some()
        || reference.qualifier.as_deref().is_none_or(|owner| {
            site.facts.imports.iter().any(|import| {
                import
                    .module
                    .rsplit(['.', '/'])
                    .next()
                    .is_some_and(|module| module == owner)
            })
        });
    through_module
        && (is_script(language) || matches!(language, CodeLanguage::Python | CodeLanguage::Go))
}
