use std::collections::{BTreeMap, BTreeSet};

use super::Affected;
use crate::graph::CodeGraph;
use crate::resolve::Resolver;
use crate::CodeLanguage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Runner {
    Cargo,
    /// Documentation examples, which `cargo test --doc` runs for a whole package.
    CargoDoc,
    Pytest,
    Go,
    /// A JavaScript or TypeScript runner that takes file paths, such as Vitest or Jest.
    Script,
    /// The graph knows the test but not how to start it.
    Other,
}

/// A test to run. `name` is `None` when the whole file or package has to run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TestTarget {
    pub runner: Runner,
    pub repo: String,
    pub package: Option<String>,
    pub path: String,
    /// The symbol path of the test inside its file.
    pub name: Option<String>,
}

/// Arguments for one start of a test runner. Never pass them through a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedRun {
    pub runner: Runner,
    pub repo: String,
    pub arguments: Vec<String>,
}

fn runner(language: CodeLanguage) -> Runner {
    match language {
        CodeLanguage::Rust => Runner::Cargo,
        CodeLanguage::Python => Runner::Pytest,
        CodeLanguage::Go => Runner::Go,
        CodeLanguage::TypeScript | CodeLanguage::Tsx | CodeLanguage::JavaScript => Runner::Script,
        CodeLanguage::Java | CodeLanguage::Cpp | CodeLanguage::Json => Runner::Other,
    }
}

pub(super) fn tests(
    graph: &CodeGraph,
    resolver: &mut Resolver<'_>,
    affected: &[Affected],
) -> Vec<TestTarget> {
    let mut found = BTreeSet::new();
    let mut touched = BTreeSet::new();
    for item in affected {
        let id = item.symbol;
        touched.insert(id.file);
        let Some(facts) = graph.facts_of(id.file) else {
            continue;
        };
        let whole_file = facts.symbols.first().is_some_and(|module| module.is_test);
        let is_test = graph.symbol(id).is_some_and(|symbol| symbol.is_test);
        if whole_file || is_test {
            found.insert(TestTarget {
                runner: runner(facts.language),
                repo: item.location.repo.clone(),
                package: resolver.package_name(id.file).map(str::to_string),
                path: item.location.path.clone(),
                name: (!whole_file).then(|| item.location.qualified_name.clone()),
            });
        }
    }
    touched.retain(|file| {
        graph
            .facts_of(*file)
            .is_some_and(|facts| facts.language == CodeLanguage::Rust)
    });
    for (file, entry) in &graph.files {
        let documented = entry.facts.as_ref().is_some_and(|facts| facts.has_doctests);
        if documented && touched.iter().any(|other| resolver.can_use(*file, *other)) {
            let package = resolver.package_name(*file).map(str::to_string);
            found.insert(TestTarget {
                runner: Runner::CargoDoc,
                repo: entry.repo.clone(),
                path: if package.is_none() {
                    entry.path.clone()
                } else {
                    String::new()
                },
                package,
                name: None,
            });
        }
    }
    found.into_iter().collect()
}

fn plain(path: &str) -> String {
    if path.starts_with('-') {
        format!("./{path}")
    } else {
        path.to_string()
    }
}

fn last(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

pub(super) fn plan(tests: &[TestTarget]) -> Vec<PlannedRun> {
    let mut groups: BTreeMap<(Runner, &str, String), BTreeSet<String>> = BTreeMap::new();
    for test in tests {
        let (group, item) = match test.runner {
            Runner::Cargo => (
                test.package.clone().unwrap_or_default(),
                test.name
                    .as_deref()
                    .map(last)
                    .unwrap_or_default()
                    .to_string(),
            ),
            Runner::CargoDoc => (test.package.clone().unwrap_or_default(), String::new()),
            Runner::Pytest => {
                let name = test.name.as_deref().map(|name| format!("::{name}"));
                (
                    String::new(),
                    plain(&test.path) + name.as_deref().unwrap_or_default(),
                )
            }
            Runner::Go => (
                test.path
                    .rsplit_once('/')
                    .map_or("", |(directory, _)| directory)
                    .to_string(),
                test.name
                    .as_deref()
                    .map(last)
                    .unwrap_or_default()
                    .to_string(),
            ),
            Runner::Script => (String::new(), plain(&test.path)),
            Runner::Other => continue,
        };
        groups
            .entry((test.runner, &test.repo, group))
            .or_default()
            .insert(item);
    }
    groups
        .into_iter()
        .map(|((runner, repo, group), items)| {
            let package = || {
                let named = !group.is_empty();
                let flags = named.then(|| ["-p".to_string(), group.clone()]);
                std::iter::once("test".to_string()).chain(flags.into_iter().flatten())
            };
            let arguments = match runner {
                Runner::Cargo => package()
                    .chain(std::iter::once("--".to_string()))
                    .chain(items)
                    .collect(),
                Runner::CargoDoc => package()
                    .chain(std::iter::once("--doc".to_string()))
                    .collect(),
                Runner::Go => {
                    let names: Vec<String> = items.into_iter().collect();
                    vec![
                        "test".into(),
                        format!("./{group}"),
                        "-run".into(),
                        format!("^({})$", names.join("|")),
                    ]
                }
                Runner::Pytest | Runner::Script | Runner::Other => items.into_iter().collect(),
            };
            PlannedRun {
                runner,
                repo: repo.to_string(),
                arguments,
            }
        })
        .collect()
}
