//! Rust rules: module paths, declared types and which values a function can hold.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use super::{Candidate, Resolver, Site, Usage};
use crate::graph::SymbolId;
use crate::modules::{directory, join_relative, rust_import_paths, rust_module_path};
use crate::reach::Reach;
use crate::symbols::{ImportKind, Symbol, SymbolKind, CONVERSION, OPEN_TYPE};
use crate::CodeLanguage;

impl<'g> Resolver<'g> {
    pub(super) fn rust_path(&mut self, file: u32) -> Option<Rc<[String]>> {
        if let Some(found) = self.module_paths.get(&file) {
            return found.clone();
        }
        if let Some((parent, name)) = self.declared_modules().get(&file).cloned() {
            if parent != file {
                self.module_paths.insert(file, None);
                let mut path = self.rust_path(parent).map(|path| path.to_vec());
                if let Some(path) = &mut path {
                    path.push(name);
                }
                let found = path.map(Rc::from);
                self.module_paths.insert(file, found.clone());
                return found;
            }
        }
        let package = self.package(file);
        let found = package
            .and_then(|index| self.packages.get(index))
            .zip(self.graph.files.get(&file))
            .map(|(package, entry)| {
                let relative = entry
                    .path
                    .strip_prefix(&package.directory)
                    .unwrap_or(&entry.path)
                    .trim_start_matches('/');
                Rc::from(rust_module_path(&package.name, relative))
            });
        self.module_paths.insert(file, found.clone());
        found
    }

    /// Files whose module is declared with a `path` attribute, with the declaring file.
    pub(super) fn declared_modules(&mut self) -> &HashMap<u32, (u32, String)> {
        let graph = self.graph;
        self.declared.get_or_insert_with(|| {
            let mut declared = HashMap::new();
            for (file, entry) in &graph.files {
                let modules = entry.facts.iter().flat_map(|facts| &facts.module_files);
                for (name, path) in modules {
                    let target = join_relative(directory(&entry.path), path)
                        .and_then(|path| graph.file_id(&entry.repo, &path));
                    if let Some(target) = target {
                        declared.entry(target).or_insert((*file, name.clone()));
                    }
                }
            }
            declared
        })
    }

    /// The Rust path of the module that holds a symbol, with inline modules.
    pub(super) fn rust_scope(&mut self, id: SymbolId) -> Option<Vec<String>> {
        let mut path = self.rust_path(id.file)?.to_vec();
        let facts = self.graph.facts_of(id.file)?;
        let mut inline = Vec::new();
        let mut cursor = facts.symbols.get(id.index as usize)?.parent;
        while let Some(parent) = cursor.and_then(|at| facts.symbols.get(at as usize)) {
            if parent.kind == SymbolKind::Namespace {
                inline.push(parent.name.clone());
            }
            cursor = parent.parent;
        }
        path.extend(inline.into_iter().rev());
        Some(path)
    }

    /// Narrows the candidates by the declared type of the value before the dot.
    ///
    /// `None` means the type is not known.
    pub(super) fn received(
        &self,
        site: &Site<'g>,
        candidates: &mut Vec<Candidate<'g>>,
    ) -> Option<Vec<SymbolId>> {
        let receiver = site.reference.receiver.as_ref()?;
        let mut types: BTreeSet<&str> = receiver.types.iter().map(String::as_str).collect();
        self.expand_aliases(&mut types)?;
        for field in &receiver.fields {
            types = self.field_types(&types, field)?;
            self.expand_aliases(&mut types)?;
        }
        if types.contains(OPEN_TYPE) {
            candidates.retain(|candidate| {
                owns(&types, candidate.symbol)
                    || candidate.symbol.implements.is_some()
                    || self.is_open(candidate.symbol)
            });
            return Some(Vec::new());
        }
        let found: Vec<SymbolId> = candidates
            .iter()
            .filter(|candidate| owns(&types, candidate.symbol))
            .map(|candidate| candidate.id)
            .collect();
        if found.is_empty() {
            let derefs = self.graph.symbols_named("deref").into_iter().any(|id| {
                self.graph.symbol(id).is_some_and(|symbol| {
                    symbol
                        .container
                        .as_deref()
                        .is_some_and(|owner| types.contains(owner))
                })
            });
            if derefs {
                return None;
            }
            candidates.retain(|candidate| self.is_open(candidate.symbol));
        }
        Some(found)
    }

    /// Whether a member can be reached from types that do not declare it.
    pub(super) fn is_open(&self, symbol: &Symbol) -> bool {
        let Some(container) = symbol.container.as_deref() else {
            return true;
        };
        self.graph.definitions.get(container).is_none_or(|ids| {
            ids.iter().any(|id| {
                self.graph.symbol(*id).is_some_and(|symbol| {
                    matches!(symbol.kind, SymbolKind::Trait | SymbolKind::Generated)
                })
            })
        })
    }

    pub(super) fn rust_symbols(&self, name: &str) -> impl Iterator<Item = &'g Symbol> {
        let graph = self.graph;
        graph
            .definitions
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|id| {
                let facts = graph.facts_of(id.file)?;
                (facts.language == CodeLanguage::Rust)
                    .then(|| facts.symbols.get(id.index as usize))
                    .flatten()
            })
    }

    /// Adds what type aliases stand for. `None` means a type cannot be read from its source.
    pub(super) fn expand_aliases(&self, types: &mut BTreeSet<&'g str>) -> Option<()> {
        let mut pending: Vec<&str> = types.iter().copied().collect();
        while let Some(name) = pending.pop() {
            for symbol in self.rust_symbols(name) {
                if matches!(symbol.kind, SymbolKind::Generated | SymbolKind::Field) {
                    return None;
                }
                for (field, targets) in &symbol.fields {
                    if !field.is_empty() {
                        continue;
                    }
                    if targets.is_empty() {
                        return None;
                    }
                    for target in targets {
                        if types.insert(target) {
                            pending.push(target);
                        }
                    }
                }
            }
        }
        Some(())
    }

    pub(super) fn field_types(
        &self,
        owners: &BTreeSet<&'g str>,
        field: &str,
    ) -> Option<BTreeSet<&'g str>> {
        let mut found = BTreeSet::new();
        for owner in owners {
            for symbol in self.rust_symbols(owner) {
                for (name, types) in &symbol.fields {
                    if name == field {
                        if types.is_empty() {
                            return None;
                        }
                        found.extend(types.iter().map(String::as_str));
                    }
                }
            }
        }
        (!found.is_empty()).then_some(found)
    }

    /// Treats a Rust owner as a type alias, a type or a module, in that order.
    pub(super) fn rust_owned(
        &mut self,
        site: &Site<'g>,
        owner: &str,
        candidates: &mut Vec<Candidate<'g>>,
    ) -> Vec<SymbolId> {
        let graph = self.graph;
        let mut known = false;
        let mut types: BTreeSet<&str> = BTreeSet::new();
        for symbol in self.rust_symbols(owner) {
            known |= symbol.kind.is_type();
            types.extend(symbol.names().filter(|name| *name == owner));
        }
        if !types.is_empty() {
            if self.expand_aliases(&mut types).is_none() {
                return Vec::new();
            }
            let aliased: Vec<SymbolId> = candidates
                .iter()
                .filter(|candidate| owns(&types, candidate.symbol))
                .map(|candidate| candidate.id)
                .collect();
            if aliased.is_empty() && known {
                candidates.retain(|candidate| self.is_open(candidate.symbol));
            }
            return aliased;
        }
        if owner.starts_with(char::is_uppercase) {
            candidates.retain(|candidate| {
                candidate.symbol.kind.is_member()
                    && candidate
                        .symbol
                        .container
                        .as_deref()
                        .is_none_or(|container| !graph.definitions.contains_key(container))
            });
            return Vec::new();
        }
        candidates.retain(|candidate| !candidate.symbol.kind.is_member());
        let own = self.package(site.file);
        let mut found = Vec::new();
        for candidate in candidates.iter() {
            let scope = self.rust_scope(candidate.id);
            let named = scope.is_some_and(|scope| scope.last().is_some_and(|m| m == owner));
            if named && own.is_some() && self.package(candidate.id.file) == own {
                found.push(candidate.id);
            }
        }
        if found.is_empty() && !matches!(owner, "crate" | "super") && !self.is_module(owner) {
            candidates.clear();
        }
        found
    }

    /// Whether a crate, a module file or an inline module has this name.
    pub(super) fn is_module(&mut self, name: &str) -> bool {
        if self.modules.is_none() {
            let graph = self.graph;
            let mut modules: BTreeSet<String> = self
                .packages
                .iter()
                .map(|package| package.name.replace('-', "_"))
                .collect();
            for (file, entry) in &graph.files {
                let Some(facts) = &entry.facts else { continue };
                if facts.language != CodeLanguage::Rust {
                    continue;
                }
                modules.extend(self.rust_path(*file).iter().flat_map(|path| path.to_vec()));
                modules.extend(facts.symbols.first().map(|module| module.name.clone()));
                modules.extend(
                    facts
                        .symbols
                        .iter()
                        .filter(|symbol| symbol.kind == SymbolKind::Namespace)
                        .map(|symbol| symbol.name.clone()),
                );
            }
            self.modules = Some(modules);
        }
        self.modules
            .as_ref()
            .is_some_and(|modules| modules.contains(name))
    }

    /// Whether `from` can come by a value that has the member `target`.
    pub(super) fn can_hold(&mut self, from: SymbolId, target: SymbolId) -> bool {
        let graph = self.graph;
        let Some(symbol) = graph.symbol(target) else {
            return false;
        };
        if !symbol.kind.is_member() {
            return true;
        }
        let mut owners = [&symbol.container, &symbol.implements]
            .into_iter()
            .flatten()
            .filter(|owner| graph.definitions.contains_key(owner.as_str()))
            .peekable();
        if owners.peek().is_none() {
            return true;
        }
        let reach = self.reach();
        owners.any(|owner| reach.holds(from, owner))
            || symbol
                .implements
                .as_deref()
                .or(symbol.container.as_deref())
                .is_some_and(|name| {
                    let is_trait = self
                        .rust_symbols(name)
                        .any(|symbol| symbol.kind == SymbolKind::Trait);
                    is_trait && self.is_in_scope(from.file, name)
                })
    }

    pub(crate) fn reach(&mut self) -> Rc<Reach<'g>> {
        let graph = self.graph;
        Rc::clone(self.reach.get_or_insert_with(|| Rc::new(Reach::new(graph))))
    }

    /// Whether a file defines or imports a name, directly or through a glob.
    pub(super) fn is_in_scope(&mut self, file: u32, name: &str) -> bool {
        let graph = self.graph;
        let mut seen = BTreeSet::from([file]);
        let mut pending = vec![file];
        while let Some(at) = pending.pop() {
            let Some(facts) = graph.facts_of(at) else {
                continue;
            };
            let defined = facts
                .symbols
                .iter()
                .any(|symbol| !symbol.kind.is_member() && symbol.names().any(|own| own == name));
            let imported = facts
                .imports
                .iter()
                .any(|import| import.name.as_deref() == Some(name));
            if defined || imported {
                return true;
            }
            let Some(own) = self.rust_path(at) else {
                return true;
            };
            for import in facts.imports.iter().filter(|i| i.kind == ImportKind::Glob) {
                for path in rust_import_paths(&own, &import.module) {
                    for found in self.files_of_module(&path) {
                        if seen.insert(found) {
                            pending.push(found);
                        }
                    }
                }
            }
        }
        false
    }

    /// The files that hold a module. An inline module is held by the file of its parent.
    pub(super) fn files_of_module(&mut self, path: &[String]) -> Vec<u32> {
        if self.module_files.is_empty() {
            let graph = self.graph;
            for (file, entry) in &graph.files {
                let language = entry.facts.as_ref().map(|facts| facts.language);
                if language == Some(CodeLanguage::Rust) {
                    if let Some(path) = self.rust_path(*file) {
                        self.module_files
                            .entry(path.join("::"))
                            .or_default()
                            .push(*file);
                    }
                }
            }
        }
        (1..=path.len())
            .rev()
            .find_map(|length| self.module_files.get(&path[..length].join("::")))
            .cloned()
            .unwrap_or_default()
    }

    /// Whether every caller of a trait method can be found by name.
    ///
    /// Callers in a package below the implementation cannot name the implementing type, and
    /// callers of an outside trait are not in the graph.
    pub(crate) fn is_called_by_name(&mut self, id: SymbolId, implements: &str) -> bool {
        let package = self.package(id.file);
        let graph = self.graph;
        let hidden = graph.symbol(id).is_some_and(|symbol| symbol.test_only);
        let traits = graph.definitions.get(implements).into_iter().flatten();
        traits.copied().any(|found| {
            graph
                .symbol(found)
                .is_some_and(|symbol| symbol.kind == SymbolKind::Trait)
                && self.package(found.file) == package
                && (!hidden || found.file == id.file)
        })
    }

    /// Code that may convert a value into `container` without naming the conversion.
    pub(crate) fn converters(&mut self, file: u32, container: &str) -> Vec<Usage> {
        let graph = self.graph;
        let reach = self.reach();
        let mut found = Vec::new();
        for name in [CONVERSION, "into", "try_into"] {
            for slot in graph.references.get(name).into_iter().flatten() {
                let Some(reference) = graph.reference(*slot) else {
                    continue;
                };
                let from = SymbolId {
                    file: slot.file,
                    index: reference.from,
                };
                if reach.holds(from, container) && self.can_use(slot.file, file) {
                    found.push(Usage {
                        from,
                        line: reference.line,
                        is_call: true,
                        exact: false,
                    });
                }
            }
        }
        found
    }
}

fn owns(types: &BTreeSet<&str>, symbol: &Symbol) -> bool {
    [&symbol.container, &symbol.implements]
        .into_iter()
        .flatten()
        .any(|owner| types.contains(owner.as_str()))
}
