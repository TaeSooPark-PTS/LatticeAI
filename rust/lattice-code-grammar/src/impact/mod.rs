//! Finds what a change can affect, and the smallest known set of tests that covers it.
//!
//! The analysis walks the reverse symbol graph from the symbols whose tokens changed. It is
//! static. Effects that no name connects, such as a service call or a file found by listing a
//! directory, are not visible to it. When a change is known to be beyond the analysis the
//! result carries a reason in [`Impact::uncertain`] and every test should run.

mod seeds;
mod select;

pub use select::{PlannedRun, Runner, TestTarget};

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use crate::diff::{changes, Change, DiffError};
use crate::graph::{CodeGraph, Location, SymbolId};
use crate::resolve::Resolver;
use crate::symbols::{ImportKind, Symbol, SymbolKind};

/// Why the affected tests cannot be bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Uncertainty {
    /// A manifest, a lock file or a build script changed.
    Build,
    /// No code names the file, and its format may still influence code.
    Unsupported,
    /// The graph does not hold the current text of the file.
    StaleIndex,
    /// The file has syntax errors, so symbols may be missing.
    SyntaxErrors,
    /// Code that runs when the package loads changed.
    Initializer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affected {
    pub symbol: SymbolId,
    pub location: Location,
    pub kind: SymbolKind,
    pub exported: bool,
    /// Steps from the nearest changed symbol. A changed symbol has distance zero.
    pub distance: u32,
    /// The symbol this one depends on, on the shortest path to the change.
    pub cause: Option<SymbolId>,
    /// Every step on that path was singled out by the source and not guessed from a name.
    pub exact: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Impact {
    /// Affected symbols, nearest first.
    pub affected: Vec<Affected>,
    pub tests: Vec<TestTarget>,
    /// Files without a known effect on code, such as prose.
    pub ignored: Vec<String>,
    /// When this is not empty, run every test and not only `tests`.
    pub uncertain: Vec<(Uncertainty, String)>,
}

impl Impact {
    pub fn must_run_all(&self) -> bool {
        !self.uncertain.is_empty()
    }

    /// Affected symbols that other packages can name.
    pub fn public_api(&self) -> impl Iterator<Item = &Affected> {
        self.affected
            .iter()
            .filter(|item| item.exported && item.kind != SymbolKind::Module)
    }

    pub fn files(&self) -> BTreeSet<(&str, &str)> {
        self.affected
            .iter()
            .map(|item| (item.location.repo.as_str(), item.location.path.as_str()))
            .collect()
    }

    /// One test run for each runner and package.
    pub fn plan(&self) -> Vec<PlannedRun> {
        select::plan(&self.tests)
    }
}

#[derive(Clone, Copy)]
struct Step {
    distance: u32,
    cause: Option<SymbolId>,
    exact: bool,
}

/// Collects symbols in breadth-first order and remembers how each was reached.
#[derive(Default)]
struct Frontier {
    steps: BTreeMap<SymbolId, Step>,
    pending: VecDeque<SymbolId>,
}

impl Frontier {
    fn seed(&mut self, symbol: SymbolId) {
        self.reach(symbol, 0, None, true);
    }

    fn reach(&mut self, symbol: SymbolId, distance: u32, cause: Option<SymbolId>, exact: bool) {
        self.steps.entry(symbol).or_insert_with(|| {
            self.pending.push_back(symbol);
            Step {
                distance,
                cause,
                exact,
            }
        });
    }
}

struct Analysis<'g> {
    graph: &'g CodeGraph,
    resolver: Resolver<'g>,
    frontier: Frontier,
    children: HashMap<u32, HashMap<u32, Vec<u32>>>,
    uncertain: BTreeSet<(Uncertainty, String)>,
    ignored: Vec<String>,
}

/// Analyses the output of `git diff` for one repository.
///
/// The graph must already hold the state after the change. `read` returns current file texts.
pub fn analyze_diff(
    graph: &CodeGraph,
    repo: &str,
    diff: &str,
    read: impl FnMut(&str) -> Option<String>,
) -> Result<Impact, DiffError> {
    Ok(analyze(graph, repo, &changes(diff, read)?))
}

/// Analyses changed files of one repository. The graph must hold the state after the change.
pub fn analyze(graph: &CodeGraph, repo: &str, changes: &[Change]) -> Impact {
    let mut analysis = Analysis {
        graph,
        resolver: graph.resolver(),
        frontier: Frontier::default(),
        children: HashMap::new(),
        uncertain: BTreeSet::new(),
        ignored: Vec::new(),
    };
    for change in changes {
        analysis.seed_change(repo, change);
    }
    analysis.spread();
    analysis.finish()
}

impl<'g> Analysis<'g> {
    fn spread(&mut self) {
        while let Some(id) = self.frontier.pending.pop_front() {
            let Some(step) = self.frontier.steps.get(&id).copied() else {
                continue;
            };
            let graph = self.graph;
            let Some(symbol) = graph.symbol(id) else {
                continue;
            };
            let next = step.distance + 1;
            for usage in self.resolver.usages(id) {
                let exact = step.exact && usage.exact;
                self.frontier.reach(usage.from, next, Some(id), exact);
            }
            let converts = matches!(symbol.implements.as_deref(), Some("From" | "TryFrom"));
            if let (true, true, Some(container)) =
                (converts, symbol.kind.is_member(), &symbol.container)
            {
                for usage in self.resolver.converters(id.file, container) {
                    self.frontier.reach(usage.from, next, Some(id), false);
                }
            }
            let mut related = self.members(id, symbol);
            related.extend(self.owners(id, symbol));
            related.extend(self.loaders(id, symbol));
            for symbol in related {
                self.frontier.reach(symbol, next, Some(id), step.exact);
            }
        }
    }

    fn children(&mut self, id: SymbolId) -> Vec<SymbolId> {
        let graph = self.graph;
        let by_parent = self.children.entry(id.file).or_insert_with(|| {
            let mut found: HashMap<u32, Vec<u32>> = HashMap::new();
            let symbols = graph.facts_of(id.file).map(|facts| &facts.symbols);
            for (index, symbol) in (0u32..).zip(symbols.into_iter().flatten()) {
                if let Some(parent) = symbol.parent {
                    found.entry(parent).or_default().push(index);
                }
            }
            found
        });
        by_parent
            .get(&id.index)
            .into_iter()
            .flatten()
            .map(|index| SymbolId {
                file: id.file,
                index: *index,
            })
            .collect()
    }

    /// Code that depends on the symbol by being inside it.
    fn members(&mut self, id: SymbolId, symbol: &Symbol) -> Vec<SymbolId> {
        if symbol.kind.is_type() {
            return self.children(id);
        }
        if !symbol.kind.is_module() {
            return Vec::new();
        }
        let mut tests = Vec::new();
        let mut pending = self.children(id);
        while let Some(child) = pending.pop() {
            pending.extend(self.children(child));
            if self.graph.symbol(child).is_some_and(|child| child.is_test) {
                tests.push(child);
            }
        }
        tests
    }

    /// Definitions that expose the symbol without a reference to its name.
    fn owners(&mut self, id: SymbolId, symbol: &Symbol) -> Vec<SymbolId> {
        let mut found = Vec::new();
        let converts = matches!(symbol.implements.as_deref(), Some("From" | "TryFrom"));
        let named = symbol
            .implements
            .as_deref()
            .is_some_and(|implements| self.resolver.is_called_by_name(id, implements));
        let implicit = symbol.implicit && !converts && !named;
        if let (true, Some(container)) = (implicit, &symbol.container) {
            found.extend(self.types_named(id.file, container));
        }
        let parent = symbol.parent.map(|index| SymbolId {
            file: id.file,
            index,
        });
        let holder = parent.and_then(|parent| Some((parent, self.graph.symbol(parent)?.kind)));
        if let Some((parent, kind)) = holder {
            let nested = !kind.is_type() && !kind.is_module();
            if nested || (symbol.kind.is_member() && symbol.container.is_none()) {
                found.push(parent);
            }
        }
        found
    }

    /// The types a container name means, preferring those of the same package.
    fn types_named(&mut self, file: u32, name: &str) -> Vec<SymbolId> {
        let mut types = self.graph.symbols_named(name);
        types.retain(|id| {
            self.graph
                .symbol(*id)
                .is_some_and(|symbol| symbol.kind.is_type() || symbol.kind == SymbolKind::Generated)
        });
        let near: Vec<SymbolId> = types.iter().copied().filter(|id| id.file == file).collect();
        if near.is_empty() {
            types.retain(|id| self.resolver.can_use(file, id.file));
            types
        } else {
            near
        }
    }

    /// Code affected through loading the file and not through a name in it.
    fn loaders(&mut self, id: SymbolId, symbol: &Symbol) -> Vec<SymbolId> {
        let mut found = Vec::new();
        let is_module = symbol.kind == SymbolKind::Module;
        let is_export = is_module || symbol.parent == Some(0);
        if !is_export {
            return found;
        }
        for (importer, kind) in self.resolver.importers(id.file) {
            if is_module || kind == ImportKind::Dynamic {
                found.push(importer);
            }
        }
        let graph = self.graph;
        let Some(entry) = graph.files.get(&id.file) else {
            return found;
        };
        if is_module && entry.path.rsplit('/').next() == Some("conftest.py") {
            let directory = entry.path.trim_end_matches("conftest.py");
            for (file, other) in &graph.files {
                if other.repo == entry.repo && other.path.starts_with(directory) {
                    let symbols = other.facts.as_ref().map(|facts| &facts.symbols);
                    found.extend(
                        (0u32..)
                            .zip(symbols.into_iter().flatten())
                            .filter(|(_, symbol)| symbol.is_test)
                            .map(|(index, _)| SymbolId { file: *file, index }),
                    );
                }
            }
        }
        if symbol.name == "main" && entry.path.ends_with(".rs") {
            for (name, users) in &graph.assets {
                if name.starts_with(crate::symbols::BINARY_VARIABLE) {
                    for user in users {
                        if self.resolver.can_use(user.file, id.file) {
                            found.push(*user);
                        }
                    }
                }
            }
        }
        found
    }

    fn finish(mut self) -> Impact {
        let mut affected: Vec<Affected> = self
            .frontier
            .steps
            .iter()
            .filter_map(|(id, step)| {
                let symbol = self.graph.symbol(*id)?;
                Some(Affected {
                    symbol: *id,
                    location: self.graph.location(*id)?,
                    kind: symbol.kind,
                    exported: symbol.exported,
                    distance: step.distance,
                    cause: step.cause,
                    exact: step.exact,
                })
            })
            .collect();
        affected.sort_by(|a, b| {
            (a.distance, &a.location, a.symbol).cmp(&(b.distance, &b.location, b.symbol))
        });
        let tests = select::tests(self.graph, &mut self.resolver, &affected);
        self.ignored.sort();
        Impact {
            affected,
            tests,
            ignored: self.ignored,
            uncertain: self.uncertain.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests;
