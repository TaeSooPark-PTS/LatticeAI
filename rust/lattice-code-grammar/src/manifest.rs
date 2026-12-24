//! Package manifests: which package a file belongs to and what the package depends on.

use std::collections::BTreeMap;

use crate::{CodeLanguage, Node, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ecosystem {
    Cargo,
    Npm,
    Go,
}

impl Ecosystem {
    pub fn from_path(path: &str) -> Option<Self> {
        match path.rsplit('/').next()? {
            "Cargo.toml" => Some(Self::Cargo),
            "package.json" => Some(Self::Npm),
            "go.mod" => Some(Self::Go),
            _ => None,
        }
    }

    pub fn covers(self, language: CodeLanguage) -> bool {
        match self {
            Self::Cargo => language == CodeLanguage::Rust,
            Self::Npm => matches!(
                language,
                CodeLanguage::TypeScript | CodeLanguage::Tsx | CodeLanguage::JavaScript
            ),
            Self::Go => language == CodeLanguage::Go,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub ecosystem: Ecosystem,
    /// `None` for a workspace root that is not a package itself.
    pub name: Option<String>,
    /// The name used in source code, mapped to the package name.
    pub dependencies: BTreeMap<String, String>,
    /// Renames a Cargo workspace root gives to inherited dependencies.
    pub workspace_dependencies: BTreeMap<String, String>,
}

impl Manifest {
    pub fn parse(path: &str, text: &str) -> Option<Self> {
        let ecosystem = Ecosystem::from_path(path)?;
        let mut manifest = Self {
            ecosystem,
            name: None,
            dependencies: BTreeMap::new(),
            workspace_dependencies: BTreeMap::new(),
        };
        match ecosystem {
            Ecosystem::Cargo => manifest.read_cargo(text),
            Ecosystem::Npm => manifest.read_npm(text)?,
            Ecosystem::Go => manifest.read_go(text),
        }
        Some(manifest)
    }

    fn read_cargo(&mut self, text: &str) {
        let mut section: Vec<String> = Vec::new();
        for line in logical_lines(text) {
            if let Some(header) = line.strip_prefix('[') {
                section = key_path(header.trim_matches(['[', ']', ' ']));
                if let Some((name, workspace)) = dependency_table(&section) {
                    self.depend(name, None, workspace);
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let mut path = section.clone();
            path.extend(key_path(key.trim()));
            let value = value.trim();
            if path == ["package", "name"] {
                self.name = quoted(value);
            } else if let Some((name, workspace)) = dependency_table(&path) {
                let renamed = inline_value(value, "package");
                self.depend(name, renamed, workspace);
            } else if let Some((last, table)) = path.split_last() {
                if let (Some((name, workspace)), "package") =
                    (dependency_table(table), last.as_str())
                {
                    self.depend(name, quoted(value), workspace);
                }
            }
        }
    }

    fn depend(&mut self, name: &str, package: Option<String>, workspace: bool) {
        let table = if workspace {
            &mut self.workspace_dependencies
        } else {
            &mut self.dependencies
        };
        match package {
            Some(package) => {
                table.insert(name.to_string(), package);
            }
            None => {
                table
                    .entry(name.to_string())
                    .or_insert_with(|| name.to_string());
            }
        }
    }

    fn read_npm(&mut self, text: &str) -> Option<()> {
        let mut parser = Parser::new();
        parser.set_language(&CodeLanguage::Json.language()).ok()?;
        let tree = parser.parse(text, None)?;
        let root = tree.root_node().named_child(0)?;
        for (key, value) in json_pairs(root, text) {
            if key == "name" {
                self.name = quoted(node_text(value, text));
            } else if key.to_ascii_lowercase().ends_with("dependencies") {
                for (name, _) in json_pairs(value, text) {
                    self.depend(name, None, false);
                }
            }
        }
        Some(())
    }

    fn read_go(&mut self, text: &str) {
        let mut in_require = false;
        for line in text.lines() {
            let line = line.split("//").next().unwrap_or("").trim();
            if let Some(name) = line.strip_prefix("module ") {
                self.name = Some(name.trim_matches(['"', ' ']).to_string());
            } else if line.starts_with("require (") {
                in_require = true;
            } else if line == ")" {
                in_require = false;
            } else {
                let entry = line
                    .strip_prefix("require ")
                    .or_else(|| in_require.then_some(line));
                if let Some(name) = entry.and_then(|entry| entry.split_whitespace().next()) {
                    self.depend(name, None, false);
                }
            }
        }
    }
}

fn node_text<'t>(node: Node<'_>, text: &'t str) -> &'t str {
    text.get(node.start_byte()..node.end_byte()).unwrap_or("")
}

fn json_pairs<'n, 't>(object: Node<'n>, text: &'t str) -> Vec<(&'t str, Node<'n>)> {
    let mut cursor = object.walk();
    object
        .named_children(&mut cursor)
        .filter_map(|pair| {
            let key = node_text(pair.child_by_field_name("key")?, text);
            Some((key.trim_matches('"'), pair.child_by_field_name("value")?))
        })
        .collect()
}

/// Joins multi-line arrays and inline tables, and drops comments.
fn logical_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for raw in text.lines() {
        let mut quote = None;
        for c in raw.chars() {
            match (quote, c) {
                (None, '#') => break,
                (None, '"' | '\'') => quote = Some(c),
                (Some(open), c) if c == open => quote = None,
                (None, '[' | '{') => depth += 1,
                (None, ']' | '}') => depth -= 1,
                _ => {}
            }
            current.push(c);
        }
        if depth <= 0 {
            depth = 0;
            let line = std::mem::take(&mut current);
            if !line.trim().is_empty() {
                lines.push(line.trim().to_string());
            }
        } else {
            current.push(' ');
        }
    }
    lines
}

fn key_path(key: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quote = None;
    for c in key.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            (None, '.') => parts.push(String::new()),
            (None, ' ') => {}
            _ => {
                if let Some(part) = parts.last_mut() {
                    part.push(c);
                }
            }
        }
    }
    parts
}

fn dependency_table(path: &[String]) -> Option<(&str, bool)> {
    let is_table = |name: &str| {
        matches!(
            name,
            "dependencies" | "dev-dependencies" | "build-dependencies"
        )
    };
    let parts: Vec<&str> = path.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["workspace", "dependencies", name] => Some((name, true)),
        [table, name] | [table, name, "workspace"] if is_table(table) => Some((name, false)),
        ["target", _, table, name] | ["target", _, table, name, "workspace"] if is_table(table) => {
            Some((name, false))
        }
        _ => None,
    }
}

fn quoted(value: &str) -> Option<String> {
    let value = value.trim();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    value[1..]
        .split_once(quote)
        .map(|(inner, _)| inner.to_string())
}

fn inline_value(table: &str, key: &str) -> Option<String> {
    let inner = table.trim().strip_prefix('{')?;
    inner.split(',').find_map(|entry| {
        let (name, value) = entry.split_once('=')?;
        (name.trim() == key).then(|| quoted(value)).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_dependencies_are_read_in_every_spelling() {
        let text = r#"
[package]
name = "app" # the binary
[dependencies]
plain = "1"
short.workspace = true
renamed = { version = "1", package = "real-name" }
multi = { version = "1", features = [
  "a", # comment ]
  "b",
] }
[dev-dependencies.table]
version = "1"
package = "table-real"
[target.'cfg(unix)'.dependencies]
unix = "1"
[features]
default = ["plain"]
[workspace.dependencies]
shared = { package = "shared-real", path = "x" }
"#;
        let manifest = Manifest::parse("a/Cargo.toml", text).unwrap();
        assert_eq!(manifest.name.as_deref(), Some("app"));
        let pairs: Vec<(&str, &str)> = manifest
            .dependencies
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("multi", "multi"),
                ("plain", "plain"),
                ("renamed", "real-name"),
                ("short", "short"),
                ("table", "table-real"),
                ("unix", "unix"),
            ]
        );
        assert_eq!(manifest.workspace_dependencies["shared"], "shared-real");
    }

    #[test]
    fn npm_and_go_manifests_name_their_dependencies() {
        let npm = Manifest::parse(
            "package.json",
            r#"{"name":"web","dependencies":{"react":"19"},"devDependencies":{"vitest":"4"}}"#,
        )
        .unwrap();
        assert_eq!(npm.name.as_deref(), Some("web"));
        assert!(npm.dependencies.contains_key("react") && npm.dependencies.contains_key("vitest"));
        let go = Manifest::parse(
            "go.mod",
            "module example.com/app\nrequire one.org/x v1.0.0\nrequire (\n\ttwo.org/y v2 // indirect\n)\n",
        )
        .unwrap();
        assert_eq!(go.name.as_deref(), Some("example.com/app"));
        assert_eq!(go.dependencies.len(), 2);
        assert!(Manifest::parse("setup.py", "").is_none());
    }
}
