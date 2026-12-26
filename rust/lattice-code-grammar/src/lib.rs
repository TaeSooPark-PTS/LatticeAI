pub mod ast;
pub mod diff;
pub mod graph;
pub mod impact;
pub mod links;
pub mod manifest;
mod modules;
mod reach;
pub mod resolve;
pub mod symbols;

use std::path::Path;

pub use tree_sitter;
pub use tree_sitter::{Language, Node, Parser, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CodeLanguage {
    Rust,
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Go,
    Java,
    Cpp,
    Json,
}

impl CodeLanguage {
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Rust),
            "py" | "pyi" => Some(Self::Python),
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "go" => Some(Self::Go),
            "java" => Some(Self::Java),
            "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "h" => Some(Self::Cpp),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    pub fn from_filename(filename: &str) -> Option<Self> {
        let lowered = filename.trim().to_ascii_lowercase();
        let path = lowered.split(['?', '#']).next().unwrap_or("");
        let extension = path.rsplit_once('.').map(|(_, ext)| ext)?;
        Self::from_extension(extension)
    }

    pub fn from_path(path: &str) -> Option<Self> {
        let extension = Path::new(path).extension()?.to_string_lossy();
        Self::from_extension(&extension)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::JavaScript => "javascript",
            Self::Go => "go",
            Self::Java => "java",
            Self::Cpp => "cpp",
            Self::Json => "json",
        }
    }

    pub fn language(self) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Java => tree_sitter_java::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::Json => tree_sitter_json::LANGUAGE.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_extensions_consistently_for_filenames_and_paths() {
        assert_eq!(
            CodeLanguage::from_filename("main.rs?v=1"),
            Some(CodeLanguage::Rust)
        );
        assert_eq!(
            CodeLanguage::from_path("src/app.tsx"),
            Some(CodeLanguage::Tsx)
        );
        assert_eq!(
            CodeLanguage::from_filename("data.json"),
            Some(CodeLanguage::Json)
        );
        assert_eq!(CodeLanguage::from_path("notes.md"), None);
    }

    #[test]
    fn every_registered_grammar_loads_into_parser() {
        let samples = [
            (CodeLanguage::Rust, "fn main() {}"),
            (CodeLanguage::Python, "def f():\n    return 1\n"),
            (CodeLanguage::TypeScript, "const x: number = 1;"),
            (CodeLanguage::Tsx, "export const A = () => <div />;"),
            (CodeLanguage::JavaScript, "function f() { return 1; }"),
            (CodeLanguage::Go, "package main\nfunc main() {}"),
            (CodeLanguage::Java, "class A { int x; }"),
            (CodeLanguage::Cpp, "int main() { return 0; }"),
            (CodeLanguage::Json, "{\"ok\": true}"),
        ];
        for (lang, src) in samples {
            let mut parser = Parser::new();
            parser.set_language(&lang.language()).expect("set language");
            let tree = parser.parse(src, None).expect("parse");
            assert!(
                !tree.root_node().has_error(),
                "syntax error for {}",
                lang.label()
            );
        }
    }
}
