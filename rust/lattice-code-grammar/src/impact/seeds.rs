use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::{Analysis, Uncertainty};
use crate::diff::Change;
use crate::graph::{digest, file_name, SymbolId};
use crate::manifest::Ecosystem;
use crate::modules::same_family;
use crate::symbols::{
    extract, Access, FileFacts, Import, ImportKind, ReferenceKind, Symbol, SymbolKind,
};
use crate::CodeLanguage;

const PROSE: [&str; 13] = [
    "md", "mdx", "rst", "adoc", "txt", "png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "pdf",
];

const BUILD_FILES: [&str; 8] = [
    "build.rs",
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "go.sum",
    "pyproject.toml",
    "uv.lock",
];

type Groups<'f> = BTreeMap<String, Vec<(u32, &'f Symbol)>>;

fn groups(facts: &FileFacts) -> Groups<'_> {
    let mut found: Groups<'_> = BTreeMap::new();
    for (index, symbol) in (0u32..).zip(&facts.symbols) {
        let name = facts.qualified_name(index);
        found.entry(name).or_default().push((index, symbol));
    }
    found
}

fn fingerprints(symbols: &[(u32, &Symbol)]) -> Vec<(SymbolKind, u64, bool)> {
    let mut found: Vec<_> = symbols
        .iter()
        .map(|(_, symbol)| (symbol.kind, symbol.fingerprint, symbol.is_test))
        .collect();
    found.sort_unstable();
    found
}

fn import_shapes(facts: &FileFacts) -> BTreeSet<Import> {
    facts
        .imports
        .iter()
        .map(|import| Import {
            from: 0,
            ..import.clone()
        })
        .collect()
}

impl Analysis<'_> {
    fn doubt(&mut self, reason: Uncertainty, path: &str) {
        self.uncertain.insert((reason, path.to_string()));
    }

    pub(super) fn seed_change(&mut self, repo: &str, change: &Change) {
        let path = change.path();
        let name = file_name(path);
        let used = self.seed_asset(repo, change);
        if Ecosystem::from_path(path).is_some() || BUILD_FILES.contains(&name) {
            return self.doubt(Uncertainty::Build, path);
        }
        let language = CodeLanguage::from_path(path).filter(|found| *found != CodeLanguage::Json);
        let Some(language) = language else {
            let extension = name.rsplit_once('.').map(|(_, extension)| extension);
            let prose =
                extension.is_some_and(|found| PROSE.contains(&found.to_ascii_lowercase().as_str()));
            if !used && prose {
                self.ignored.push(path.to_string());
            } else if !used {
                self.doubt(Uncertainty::Unsupported, path);
            }
            return;
        };
        self.seed_source(repo, change, language);
    }

    fn seed_asset(&mut self, repo: &str, change: &Change) -> bool {
        let graph = self.graph;
        let mut used = false;
        for path in [&change.old_path, &change.new_path].into_iter().flatten() {
            let is_code = CodeLanguage::from_path(path).is_some_and(|l| l != CodeLanguage::Json);
            for user in graph.assets.get(file_name(path)).into_iter().flatten() {
                let same_repo = graph
                    .files
                    .get(&user.file)
                    .is_some_and(|entry| entry.repo == repo);
                if same_repo && (!is_code || self.reads_source(*user)) {
                    self.frontier.seed(*user);
                    used = true;
                }
            }
        }
        used
    }

    /// Whether a symbol that names a source file reads it as text.
    ///
    /// Other code lists source files as data, and its behavior does not follow their content.
    fn reads_source(&self, id: SymbolId) -> bool {
        let Some(facts) = self.graph.facts_of(id.file) else {
            return false;
        };
        let in_test = [0, id.index].iter().any(|index| {
            facts
                .symbols
                .get(*index as usize)
                .is_some_and(|symbol| symbol.is_test || symbol.test_only)
        });
        in_test
            || facts.references.iter().any(|reference| {
                reference.from == id.index
                    && matches!(
                        reference.name.as_str(),
                        "include" | "include_str" | "include_bytes" | "path"
                    )
            })
    }

    fn seed_source(&mut self, repo: &str, change: &Change, language: CodeLanguage) {
        let graph = self.graph;
        let path = change.path();
        let before = change
            .old_path
            .as_deref()
            .zip(change.before.as_deref())
            .and_then(|(path, text)| extract(CodeLanguage::from_path(path)?, path, text));
        if change.old_path.is_some() && before.is_none() {
            self.doubt(Uncertainty::Unsupported, path);
        }
        let current = change
            .new_path
            .as_deref()
            .and_then(|path| Some((graph.file_id(repo, path)?, graph.entry(repo, path)?)));
        let in_step = match (&change.new_path, current, &change.after) {
            (None, _, _) => graph.file_id(repo, path).is_none(),
            (Some(_), Some((_, entry)), Some(after)) => entry.digest == digest(after),
            _ => false,
        };
        if !in_step {
            self.doubt(Uncertainty::StaleIndex, path);
        }
        let after = current.and_then(|(file, entry)| Some((file, entry.facts.as_ref()?)));
        if after.is_none() && change.new_path.is_some() {
            self.doubt(Uncertainty::Unsupported, path);
        }
        if after.is_some_and(|(_, facts)| facts.partial) {
            self.doubt(Uncertainty::SyntaxErrors, path);
        }
        let moved = change.old_path.is_some()
            && change.new_path.is_some()
            && change.old_path != change.new_path;
        let old = before.as_ref().map(groups).unwrap_or_default();
        let new = after.map(|(_, facts)| groups(facts)).unwrap_or_default();
        if let Some((file, _)) = after {
            for (name, symbols) in &new {
                let same = old
                    .get(name)
                    .is_some_and(|old| fingerprints(old) == fingerprints(symbols));
                if !same || moved {
                    for (index, symbol) in symbols {
                        let id = SymbolId {
                            file,
                            index: *index,
                        };
                        self.seed_symbol(id, symbol, path);
                    }
                }
            }
        }
        let anchor = after.map(|(file, _)| file);
        for (name, symbols) in &old {
            let kept = new.get(name).map_or(0, Vec::len);
            if kept < symbols.len() {
                for (_, symbol) in symbols {
                    self.seed_removed(symbol, language, anchor);
                }
            }
        }
        self.seed_imports(before.as_ref(), after, language);
    }

    fn seed_symbol(&mut self, id: SymbolId, symbol: &Symbol, path: &str) {
        self.frontier.seed(id);
        if symbol.kind == SymbolKind::Impl {
            for owner in self.types_named(id.file, &symbol.name) {
                self.frontier.seed(owner);
            }
        }
        if symbol.name == "init" && path.ends_with(".go") {
            self.doubt(Uncertainty::Initializer, path);
        }
    }

    /// Seeds the code that named a symbol which no longer exists.
    fn seed_removed(&mut self, symbol: &Symbol, language: CodeLanguage, anchor: Option<u32>) {
        if symbol.kind.is_module() {
            return;
        }
        for name in symbol.names() {
            self.seed_name(name, language, anchor);
        }
        let owner = match symbol.kind {
            SymbolKind::Impl => Some(symbol.name.as_str()),
            _ if symbol.implicit => symbol.container.as_deref(),
            _ => None,
        };
        for id in owner
            .map(|name| self.graph.symbols_named(name))
            .unwrap_or_default()
        {
            let family = self
                .graph
                .facts_of(id.file)
                .is_some_and(|facts| same_family(facts.language, language));
            if family {
                self.frontier.seed(id);
            }
        }
    }

    fn seed_name(&mut self, name: &str, language: CodeLanguage, anchor: Option<u32>) {
        let graph = self.graph;
        for slot in graph.references.get(name).into_iter().flatten() {
            let (Some(facts), Some(reference)) =
                (graph.facts_of(slot.file), graph.reference(*slot))
            else {
                continue;
            };
            let loose = reference.access == Access::Bare
                && reference.kind == ReferenceKind::Mention
                && reference.import.is_none()
                && anchor != Some(slot.file)
                && !facts
                    .imports
                    .iter()
                    .any(|import| import.kind == ImportKind::Glob);
            let allowed = anchor.is_none_or(|anchor| self.resolver.can_use(slot.file, anchor));
            if same_family(facts.language, language) && !loose && allowed {
                self.frontier.seed(SymbolId {
                    file: slot.file,
                    index: reference.from,
                });
            }
        }
    }

    fn seed_imports(
        &mut self,
        before: Option<&FileFacts>,
        after: Option<(u32, &FileFacts)>,
        language: CodeLanguage,
    ) {
        let (Some(before), Some((file, after))) = (before, after) else {
            return;
        };
        let (old, new) = (import_shapes(before), import_shapes(after));
        for import in old.symmetric_difference(&new) {
            if let (true, Some(name)) = (import.reexported, &import.local) {
                self.seed_name(name, language, Some(file));
            }
            let whole_file = match (import.kind, &import.local) {
                (ImportKind::Dynamic, _) => false,
                (ImportKind::Effect | ImportKind::Glob, _) | (_, None) => true,
                (_, Some(local)) => {
                    let users = self.users_of_import(file, after, import, local);
                    let is_trait = language == CodeLanguage::Rust
                        && !import.reexported
                        && local.starts_with(|c: char| c.is_uppercase() || c == '_');
                    for user in &users {
                        self.frontier.seed(*user);
                    }
                    users.is_empty() && is_trait
                }
            };
            if whole_file {
                for index in (0u32..).take(after.symbols.len()) {
                    self.frontier.seed(SymbolId { file, index });
                }
            }
        }
    }

    fn users_of_import(
        &self,
        file: u32,
        facts: &FileFacts,
        import: &Import,
        local: &str,
    ) -> HashSet<SymbolId> {
        facts
            .references
            .iter()
            .filter(|reference| {
                let linked = reference
                    .import
                    .and_then(|index| facts.imports.get(index as usize))
                    .is_some_and(|used| used.local == import.local);
                linked
                    || reference.qualifier.as_deref() == Some(local)
                    || (reference.access == Access::Bare && reference.name == local)
            })
            .map(|reference| SymbolId {
                file,
                index: reference.from,
            })
            .collect()
    }
}
