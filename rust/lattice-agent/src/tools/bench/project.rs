//! What a test needs of its project: the files it imports, and theirs.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use lattice_code_grammar::{CodeLanguage, Node};

use super::mutants::{parse, walk};
use crate::tools::safe_io::safe_read_bytes;
use crate::tools::sandbox::{Workspace, MAX_FILE_BYTES};

const MAX_FILES: usize = 200;
const SCRIPT_ENDINGS: [&str; 9] = [
    "",
    ".js",
    ".mjs",
    ".cjs",
    ".ts",
    ".mts",
    ".cts",
    ".json",
    "/index.js",
];
const MANIFESTS: [&str; 2] = ["package.json", "pyproject.toml"];

/// Modules through which a test cannot reach the code of its project.
const CLOSED_MODULES: [&str; 26] = [
    "__future__",
    "assert",
    "assert/strict",
    "asyncio",
    "collections",
    "copy",
    "datetime",
    "dataclasses",
    "decimal",
    "enum",
    "events",
    "fractions",
    "functools",
    "itertools",
    "json",
    "math",
    "random",
    "re",
    "string",
    "test",
    "timers/promises",
    "time",
    "typing",
    "unittest",
    "util",
    "uuid",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Runner {
    Node,
    Python,
}

/// Whether a path names a test by the usual conventions of its language.
pub fn is_test_path(path: &str) -> bool {
    let path = Path::new(path);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let Some((stem, _)) = name.rsplit_once('.') else {
        return false;
    };
    let folder = |names: &[&str]| {
        path.parent().is_some_and(|parent| {
            parent
                .components()
                .any(|part| names.contains(&part.as_os_str().to_string_lossy().as_ref()))
        })
    };
    match CodeLanguage::from_filename(&name) {
        Some(CodeLanguage::Python) => stem.starts_with("test_") || stem.ends_with("_test"),
        Some(CodeLanguage::JavaScript | CodeLanguage::TypeScript | CodeLanguage::Tsx) => {
            [".test", ".spec", "-test", "_test"]
                .iter()
                .any(|ending| stem.ends_with(ending))
                || stem == "test"
                || stem.starts_with("test-")
                || folder(&["__tests__"])
        }
        Some(CodeLanguage::Go) => stem.ends_with("_test"),
        Some(CodeLanguage::Rust) => {
            stem == "tests"
                || stem.ends_with("_test")
                || stem.ends_with("_tests")
                || folder(&["tests"])
        }
        Some(CodeLanguage::Java) => stem.ends_with("test") || stem.ends_with("tests"),
        Some(CodeLanguage::Cpp) => stem.starts_with("test_") || stem.ends_with("_test"),
        _ => false,
    }
}

/// The files a test runs with, by their path in the workspace.
#[derive(Debug, Default)]
pub(super) struct Closure {
    pub files: BTreeMap<PathBuf, String>,
    /// An import that names a file of the project which is not there yet.
    pub absent: bool,
    /// An import from outside the project through which the test may reach anything.
    pub open: Option<String>,
}

struct Import {
    /// The module, or nothing when it is computed while the program runs.
    module: Option<String>,
    /// Names imported from a Python module, which may be modules themselves.
    names: Vec<String>,
}

fn unquoted(node: Node<'_>, text: &str) -> Option<String> {
    (node.kind() == "string")
        .then(|| text.get(node.byte_range()))
        .flatten()
        .map(|written| written.trim_matches(['"', '\'']).to_string())
}

fn script_import(node: Node<'_>, text: &str) -> Option<Import> {
    let module = match node.kind() {
        "import_statement" | "export_statement" => {
            unquoted(node.child_by_field_name("source")?, text)
        }
        "call_expression" => {
            let called = node.child_by_field_name("function")?;
            if !matches!(text.get(called.byte_range())?, "require" | "import") {
                return None;
            }
            let arguments = node.child_by_field_name("arguments")?;
            arguments
                .named_child(0)
                .and_then(|first| unquoted(first, text))
        }
        _ => return None,
    };
    Some(Import {
        module,
        names: Vec::new(),
    })
}

fn python_imports(node: Node<'_>, text: &str) -> Vec<Import> {
    let written = |node: Node<'_>| text.get(node.byte_range()).unwrap_or_default().to_string();
    let name = |node: Node<'_>| match node.child_by_field_name("name") {
        Some(inner) if node.kind() == "aliased_import" => written(inner),
        _ => written(node),
    };
    let mut cursor = node.walk();
    let names: Vec<String> = node
        .children_by_field_name("name", &mut cursor)
        .map(name)
        .collect();
    match node.kind() {
        "import_statement" => names
            .into_iter()
            .map(|module| Import {
                module: Some(module),
                names: Vec::new(),
            })
            .collect(),
        "future_import_statement" => vec![Import {
            module: Some("__future__".into()),
            names: Vec::new(),
        }],
        "import_from_statement" => vec![Import {
            module: node.child_by_field_name("module_name").map(written),
            names,
        }],
        "call" => {
            let called = node
                .child_by_field_name("function")
                .map(written)
                .unwrap_or_default();
            let loads = matches!(
                called.as_str(),
                "__import__"
                    | "import_module"
                    | "importlib.import_module"
                    | "open"
                    | "exec"
                    | "eval"
            );
            loads
                .then_some(Import {
                    module: None,
                    names: Vec::new(),
                })
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

fn imports(language: CodeLanguage, text: &str) -> Vec<Import> {
    let Some(tree) = parse(language, text) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    walk(tree.root_node(), &mut |node| {
        if language == CodeLanguage::Python {
            found.extend(python_imports(node, text));
        } else {
            found.extend(script_import(node, text));
        }
    });
    found
}

/// `path` without `.` and `..`, or nothing when it leaves the workspace.
fn tidy(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(ending);
    PathBuf::from(name)
}

struct Reader<'a> {
    workspace: &'a Workspace,
}

impl Reader<'_> {
    fn read(&self, path: &Path) -> Option<String> {
        let target = self.workspace.resolve(&path.to_string_lossy()).ok()?;
        if !target.is_file() {
            return None;
        }
        let bytes = safe_read_bytes(self.workspace, &target, MAX_FILE_BYTES).ok()?;
        String::from_utf8(bytes).ok()
    }

    fn script(&self, from: &Path, module: &str) -> Option<(PathBuf, String)> {
        let wanted = tidy(&from.parent()?.join(module))?;
        let typed = module
            .strip_suffix(".js")
            .map(|_| wanted.with_extension("ts"));
        SCRIPT_ENDINGS
            .iter()
            .map(|ending| with_ending(&wanted, ending))
            .chain(typed)
            .find_map(|path| self.read(&path).map(|text| (path, text)))
    }

    /// The files of a Python module: its own, and those of the packages around it.
    fn python(&self, from: &Path, import: &Import) -> Vec<(PathBuf, String)> {
        let Some(module) = &import.module else {
            return Vec::new();
        };
        let dots = module.chars().take_while(|ch| *ch == '.').count();
        let mut parts: Vec<&str> = module[dots..].split('.').collect();
        parts.retain(|part| !part.is_empty());
        let folder = from.parent().unwrap_or(Path::new(""));
        let bases: Vec<PathBuf> = if dots > 0 {
            folder
                .ancestors()
                .nth(dots - 1)
                .map(Path::to_path_buf)
                .into_iter()
                .collect()
        } else {
            vec![folder.to_path_buf(), PathBuf::new(), PathBuf::from("src")]
        };
        for base in bases {
            let mut found = Vec::new();
            let mut at = base;
            for part in &parts {
                at.push(part);
                let package = at.join("__init__.py");
                found.extend(self.read(&package).map(|text| (package, text)));
            }
            let named = import.names.iter().map(|name| at.join(name));
            for path in std::iter::once(at.clone()).chain(named) {
                let file = with_ending(&path, ".py");
                found.extend(self.read(&file).map(|text| (file, text)));
            }
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }
}

/// Reads `test` with its new `content` and everything of the project that it imports.
pub(super) fn closure(
    workspace: &Workspace,
    test: &Path,
    content: &str,
    runner: Runner,
) -> Option<Closure> {
    let reader = Reader { workspace };
    let test = tidy(test)?;
    let mut out = Closure::default();
    for folder in test.ancestors().skip(1) {
        for name in MANIFESTS {
            let path = folder.join(name);
            out.files
                .extend(reader.read(&path).map(|text| (path, text)));
        }
    }
    let mut waiting = vec![(test, content.to_string())];
    while let Some((path, text)) = waiting.pop() {
        let language = CodeLanguage::from_path(&path.to_string_lossy());
        if out.files.insert(path.clone(), text.clone()).is_some() {
            continue;
        }
        if out.files.len() > MAX_FILES {
            return None;
        }
        let Some(language) = language.filter(|language| *language != CodeLanguage::Json) else {
            continue;
        };
        for import in imports(language, &text) {
            let found = match (runner, &import.module) {
                (Runner::Python, _) => reader.python(&path, &import),
                (Runner::Node, Some(module)) if module.starts_with('.') => {
                    reader.script(&path, module).into_iter().collect()
                }
                (Runner::Node, _) => Vec::new(),
            };
            if !found.is_empty() {
                waiting.extend(found);
                continue;
            }
            let module = import.module.unwrap_or_default();
            if module.starts_with('.') {
                out.absent = true;
            } else if !is_closed(&module) {
                out.open.get_or_insert(module);
            }
        }
    }
    Some(out)
}

fn is_closed(module: &str) -> bool {
    let module = module.strip_prefix("node:").unwrap_or(module);
    CLOSED_MODULES.contains(&module)
        || module.starts_with("collections.")
        || module == "unittest.mock"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_are_known_by_their_names() {
        for path in [
            "sum.test.js",
            "a/b.spec.ts",
            "__tests__/합계.js",
            "test_할인.py",
            "tests/할인_test.py",
            "tests/api.rs",
            "store_test.go",
            "SumTest.java",
        ] {
            assert!(is_test_path(path), "{path}");
        }
        for path in [
            "sum.js",
            "latest.js",
            "contest.py",
            "test.md",
            "tests/readme.txt",
            "test",
        ] {
            assert!(!is_test_path(path), "{path}");
        }
    }

    #[test]
    fn a_path_cannot_leave_the_workspace() {
        assert_eq!(tidy(Path::new("a/../b/./c.js")), Some("b/c.js".into()));
        assert_eq!(tidy(Path::new("../secret.js")), None);
        assert_eq!(tidy(Path::new("/etc/passwd")), None);
    }
}
