//! Finds the symbols and files that prose such as a decision record or an issue names.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::{CodeGraph, SymbolId};

/// A symbol named in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// Byte range of the name in the document.
    pub start: usize,
    pub end: usize,
    pub symbols: Vec<SymbolId>,
}

/// More definitions than this make a name too common to be a link.
const MAX_TARGETS: usize = 8;

fn code_spans(text: &str) -> Vec<(usize, &str)> {
    let mut spans = Vec::new();
    let mut offset = 0;
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            let mut at = offset;
            for (index, part) in line.split('`').enumerate() {
                if index % 2 == 1 && !part.is_empty() && !part.contains('\n') {
                    spans.push((at, part));
                }
                at += part.len() + 1;
            }
        }
        offset += line.len();
    }
    spans
}

fn ends_with_path(path: &str, suffix: &str) -> bool {
    path.strip_suffix(suffix)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
}

fn named(graph: &CodeGraph, span: &str) -> Vec<SymbolId> {
    let span = span.trim().trim_end_matches("()").trim_end_matches('!');
    let (path, line) = match span.rsplit_once(':') {
        Some((path, line)) if line.parse::<u32>().is_ok() => (path, line.parse::<u32>().ok()),
        _ => (span, None),
    };
    if path.contains('.') && !path.contains("::") {
        let files: Vec<SymbolId> = graph
            .files
            .iter()
            .filter(|(_, entry)| entry.facts.is_some() && ends_with_path(&entry.path, path))
            .map(|(file, entry)| SymbolId {
                file: *file,
                index: line
                    .and_then(|line| entry.facts.as_ref()?.symbol_at(line))
                    .unwrap_or(0),
            })
            .collect();
        if !files.is_empty() {
            return files;
        }
    }
    let mut parts = span.rsplit("::").flat_map(|part| part.rsplit('.'));
    let Some(name) = parts.next().filter(|name| name.len() > 2) else {
        return Vec::new();
    };
    let owner = parts.next();
    let mut symbols = graph.symbols_named(name);
    if let Some(owner) = owner {
        symbols.retain(|id| {
            let qualified = graph.location(*id).map(|location| location.qualified_name);
            let in_file = graph.files.get(&id.file).is_some_and(|entry| {
                entry
                    .path
                    .rsplit(['/', '.'])
                    .take(3)
                    .any(|part| part == owner)
            });
            in_file || qualified.is_some_and(|path| path.rsplit("::").nth(1) == Some(owner))
        });
    }
    symbols
}

/// Reads the names in inline code spans and matches them to symbols and files.
pub fn mentions(graph: &CodeGraph, text: &str) -> Vec<Mention> {
    code_spans(text)
        .into_iter()
        .filter_map(|(start, span)| {
            let symbols = named(graph, span);
            (!symbols.is_empty() && symbols.len() <= MAX_TARGETS).then(|| Mention {
                start,
                end: start + span.len(),
                symbols,
            })
        })
        .collect()
}

/// Links between documents and symbols that can be followed from both ends.
///
/// Symbols are kept by repository, path and qualified name, so links outlive a new index.
#[derive(Debug, Default)]
pub struct DocumentLinks {
    symbols: BTreeMap<String, BTreeSet<SymbolKey>>,
    documents: BTreeMap<SymbolKey, BTreeSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymbolKey {
    pub repo: String,
    pub path: String,
    pub qualified_name: String,
}

impl SymbolKey {
    pub fn of(graph: &CodeGraph, id: SymbolId) -> Option<Self> {
        let location = graph.location(id)?;
        Some(Self {
            repo: location.repo,
            path: location.path,
            qualified_name: location.qualified_name,
        })
    }
}

impl DocumentLinks {
    /// Replaces the links of one document.
    pub fn update(&mut self, graph: &CodeGraph, document: &str, text: &str) {
        self.remove(document);
        let keys: BTreeSet<SymbolKey> = mentions(graph, text)
            .into_iter()
            .flat_map(|mention| mention.symbols)
            .filter_map(|id| SymbolKey::of(graph, id))
            .collect();
        for key in &keys {
            self.documents
                .entry(key.clone())
                .or_default()
                .insert(document.to_string());
        }
        if !keys.is_empty() {
            self.symbols.insert(document.to_string(), keys);
        }
    }

    pub fn remove(&mut self, document: &str) {
        for key in self.symbols.remove(document).unwrap_or_default() {
            if let Some(documents) = self.documents.get_mut(&key) {
                documents.remove(document);
                if documents.is_empty() {
                    self.documents.remove(&key);
                }
            }
        }
    }

    pub fn symbols_in(&self, document: &str) -> impl Iterator<Item = &SymbolKey> {
        self.symbols.get(document).into_iter().flatten()
    }

    pub fn documents_for(&self, symbol: &SymbolKey) -> impl Iterator<Item = &str> {
        self.documents
            .get(symbol)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_and_symbols_find_each_other() {
        let mut graph = CodeGraph::new();
        graph.upsert(
            "app",
            "src/store.rs",
            "pub struct Store;\nimpl Store { pub fn open_all() {} }\npub fn open_all() {}\n",
        );
        let text = "We keep `Store::open_all()` and `src/store.rs:1`.\n```\n`Store`\n```\nNot `missing` or Store.";
        let found = mentions(&graph, text);
        assert_eq!(found.len(), 2);
        assert_eq!(&text[found[0].start..found[0].end], "Store::open_all()");
        assert_eq!(found[0].symbols.len(), 1);
        let mut links = DocumentLinks::default();
        links.update(&graph, "ADR-1", text);
        let keys: Vec<SymbolKey> = links.symbols_in("ADR-1").cloned().collect();
        assert_eq!(keys.len(), 2);
        assert_eq!(links.documents_for(&keys[0]).collect::<Vec<_>>(), ["ADR-1"]);
        links.update(&graph, "ADR-1", "nothing");
        assert_eq!(links.documents_for(&keys[0]).count(), 0);
        assert_eq!(links.symbols_in("ADR-1").count(), 0);
    }
}
