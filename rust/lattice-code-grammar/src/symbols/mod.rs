//! Definitions, references and imports of one source file, read from its syntax tree.
//!
//! Extraction never looks at another file. Everything that needs a second file is decided
//! later by [`crate::graph::CodeGraph`], so a changed file is the only one parsed again.

mod defs;
mod imports;
mod receivers;
mod walk;

pub(crate) use receivers::OPEN_TYPE;
pub use walk::extract;
pub(crate) use walk::{BINARY_VARIABLE, CONVERSION};

use crate::CodeLanguage;

/// Larger files are not parsed. A change to one is treated as unanalysable.
pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SymbolKind {
    /// Code of a file outside every other symbol. Always the first symbol of a file.
    Module,
    Namespace,
    Function,
    Method,
    Type,
    Trait,
    /// A Rust `impl` block. It groups methods and is never the target of a reference.
    Impl,
    Constant,
    Field,
    Macro,
    /// Another name for a definition, such as a renamed re-export.
    Alias,
    /// Items a Rust macro may define, listed under every identifier passed to it.
    Generated,
}

impl SymbolKind {
    pub fn is_type(self) -> bool {
        matches!(self, Self::Type | Self::Trait | Self::Impl)
    }

    pub fn is_member(self) -> bool {
        matches!(self, Self::Method | Self::Field)
    }

    pub fn is_module(self) -> bool {
        matches!(self, Self::Module | Self::Namespace)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// Further names of the same definition, such as `default` for a default export.
    pub aliases: Vec<String>,
    pub kind: SymbolKind,
    pub parent: Option<u32>,
    /// The type that owns a member.
    pub container: Option<String>,
    /// The trait a Rust `impl` member implements.
    pub implements: Option<String>,
    /// One-based and inclusive.
    pub start_line: u32,
    pub end_line: u32,
    pub exported: bool,
    pub is_test: bool,
    /// Compiled for tests only, so other code cannot use it.
    pub test_only: bool,
    /// A Rust function without `self`, which cannot be called with a dot.
    pub associated: bool,
    /// A runtime, a framework or an operator can call it without naming it.
    pub implicit: bool,
    /// Types named by each field. A type alias lists its target under an empty name.
    pub fields: Vec<(String, Vec<String>)>,
    /// Changes when a token of the symbol changes, not for comments, spacing or nested symbols.
    pub fingerprint: u64,
}

impl Symbol {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str()).chain(self.aliases.iter().map(String::as_str))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ReferenceKind {
    Call,
    Macro,
    Mention,
}

/// How a reference names its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Access {
    Bare,
    /// `owner::name`
    Path,
    /// `owner.name` or `owner->name`
    Dot,
}

/// What the source says about the value left of a dot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Receiver {
    /// Type names in the declared type of the first value.
    pub types: Vec<String>,
    /// Fields followed from that value.
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The name at the definition. Import renames are already undone.
    pub name: String,
    pub qualifier: Option<String>,
    pub access: Access,
    pub receiver: Option<Receiver>,
    /// Part of a signature or type and not of a function body.
    pub interface: bool,
    pub kind: ReferenceKind,
    /// Index of the symbol that contains the reference.
    pub from: u32,
    /// The import that brought in the name, or its qualifier when there is one.
    pub import: Option<u32>,
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImportKind {
    Named,
    Namespace,
    Glob,
    /// Runs the module without binding a name.
    Effect,
    /// Loads the module while running, so any of its exports may be used.
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Import {
    pub kind: ImportKind,
    /// The module as written in the source.
    pub module: String,
    pub name: Option<String>,
    pub local: Option<String>,
    pub reexported: bool,
    /// Index of the symbol that contains the import.
    pub from: u32,
}

/// Everything the graph keeps about one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    pub language: CodeLanguage,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub imports: Vec<Import>,
    /// Rust modules whose file is named by a `path` attribute, with that path.
    pub module_files: Vec<(String, String)>,
    /// Paths and file names found in string literals, for `include_str!` and similar.
    pub assets: Vec<(String, u32)>,
    /// The syntax tree had errors, so symbols may be missing.
    pub partial: bool,
    /// Documentation comments contain code blocks that `cargo test` runs.
    pub has_doctests: bool,
}

impl FileFacts {
    /// The symbol path inside the file, such as `tests::Parser::next`.
    pub fn qualified_name(&self, index: u32) -> String {
        let mut parts = Vec::new();
        let mut cursor = Some(index);
        while let Some(symbol) = cursor.and_then(|at| self.symbols.get(at as usize)) {
            if symbol.kind != SymbolKind::Module {
                parts.push(symbol.name.as_str());
                let nested = symbol
                    .parent
                    .and_then(|at| self.symbols.get(at as usize))
                    .is_some_and(|parent| parent.kind.is_type());
                if let (Some(container), false) = (&symbol.container, nested) {
                    parts.push(container);
                }
            }
            cursor = symbol.parent;
        }
        parts.reverse();
        parts.join("::")
    }

    /// The innermost symbol on a one-based line.
    pub fn symbol_at(&self, line: u32) -> Option<u32> {
        self.symbols
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, symbol)| (symbol.start_line..=symbol.end_line).contains(&line))
            .min_by_key(|(_, symbol)| symbol.end_line - symbol.start_line)
            .and_then(|(index, _)| u32::try_from(index).ok())
    }
}

/// Whether the file holds tests that are run as a whole, not one by one.
pub fn is_test_file(language: CodeLanguage, path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    let file = lowered.rsplit('/').next().unwrap_or("");
    let stem = file.split_once('.').map_or(file, |(stem, _)| stem);
    match language {
        CodeLanguage::TypeScript | CodeLanguage::Tsx | CodeLanguage::JavaScript => {
            file.contains(".test.")
                || file.contains(".spec.")
                || lowered.split('/').any(|part| part == "__tests__")
        }
        CodeLanguage::Cpp => {
            stem.ends_with("_test") || stem.ends_with("_unittest") || stem.starts_with("test_")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
