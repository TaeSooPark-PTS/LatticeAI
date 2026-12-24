//! Relates the module paths written in imports to files.

use crate::symbols::{Import, ImportKind};
use crate::CodeLanguage;

const SCRIPT_EXTENSIONS: [&str; 10] = [
    ".d.ts", ".tsx", ".ts", ".mts", ".cts", ".jsx", ".js", ".mjs", ".cjs", ".vue",
];

pub(crate) fn is_script(language: CodeLanguage) -> bool {
    matches!(
        language,
        CodeLanguage::TypeScript | CodeLanguage::Tsx | CodeLanguage::JavaScript
    )
}

/// Whether code in one language can name symbols of the other.
pub(crate) fn same_family(a: CodeLanguage, b: CodeLanguage) -> bool {
    a == b || (is_script(a) && is_script(b))
}

fn without_extension(path: &str) -> &str {
    SCRIPT_EXTENSIONS
        .iter()
        .find_map(|extension| path.strip_suffix(extension))
        .unwrap_or(path)
}

fn last(path: &str, separators: &[char]) -> String {
    let path = path.trim_end_matches(separators);
    path.rsplit(separators).next().unwrap_or(path).to_string()
}

/// Names under which an import is indexed. The module file has one of them in `file_keys`.
pub(crate) fn import_key(import: &Import) -> Vec<String> {
    let mut keys = vec![last(without_extension(&import.module), &['/', '.', ':'])];
    if import.module.contains('/') || import.module.ends_with(".h") {
        keys.push(last(&import.module, &['/']));
        keys.push(last(without_extension(&import.module), &['/']));
    }
    keys.extend(import.name.clone());
    if import.module.trim_matches(['.', '/']).is_empty() {
        keys.push(".".into());
    }
    keys.sort();
    keys.dedup();
    keys.retain(|key| !key.is_empty());
    keys
}

pub(crate) fn file_keys(path: &str) -> Vec<String> {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(path);
    let stem = without_extension(file);
    let stem = stem.strip_suffix(".py").unwrap_or(stem);
    let mut keys = vec![file.to_string(), stem.to_string()];
    if matches!(stem, "index" | "__init__") {
        keys.extend(parts.next().map(str::to_string));
        keys.push(".".into());
    }
    keys.sort();
    keys.dedup();
    keys
}

pub(crate) fn join_relative(directory: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

pub(crate) fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

fn ends_with_path(path: &str, suffix: &str) -> bool {
    path == suffix
        || path
            .strip_suffix(suffix)
            .is_some_and(|rest| rest.ends_with('/'))
}

/// Whether an import written in `importer` loads `target`, judged by the paths alone.
///
/// Rust paths need the crate name and are matched by the resolver.
pub(crate) fn loads(language: CodeLanguage, importer: &str, import: &Import, target: &str) -> bool {
    match language {
        CodeLanguage::Python => loads_python(importer, import, target),
        CodeLanguage::Cpp => ends_with_path(target, import.module.trim_start_matches(['.', '/'])),
        language if is_script(language) => {
            let target = without_extension(target);
            let target_module = target.strip_suffix("/index").unwrap_or(target);
            let module = without_extension(&import.module);
            if module.starts_with('.') {
                return join_relative(directory(importer), module)
                    .is_some_and(|path| path == target || path == target_module);
            }
            ["@/", "~/", "#/"]
                .iter()
                .find_map(|alias| module.strip_prefix(alias))
                .is_some_and(|rest| {
                    ends_with_path(target, rest) || ends_with_path(target_module, rest)
                })
        }
        _ => false,
    }
}

fn loads_python(importer: &str, import: &Import, target: &str) -> bool {
    let target = target
        .strip_suffix(".pyi")
        .or_else(|| target.strip_suffix(".py"))
        .unwrap_or(target);
    let target = target.strip_suffix("/__init__").unwrap_or(target);
    let name = import.name.as_deref().unwrap_or("");
    let dots = import.module.len() - import.module.trim_start_matches('.').len();
    let module = import.module.trim_start_matches('.').replace('.', "/");
    let submodule = [module.as_str(), name]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if dots == 0 {
        return ends_with_path(target, &module)
            || (import.kind == ImportKind::Named && ends_with_path(target, &submodule));
    }
    let up = "../".repeat(dots - 1);
    [module, submodule].iter().any(|path| {
        join_relative(directory(importer), &format!("{up}{path}"))
            .is_some_and(|path| path == target)
    })
}

/// The path of a Rust file as `crate::module` segments, given its path inside the package.
pub(crate) fn rust_module_path(package: &str, relative: &str) -> Vec<String> {
    let relative = relative.strip_suffix(".rs").unwrap_or(relative);
    let mut parts: Vec<&str> = relative.split('/').collect();
    let root = if parts.first() == Some(&"src") && parts.get(1) != Some(&"bin") {
        parts.remove(0);
        if matches!(parts.as_slice(), ["lib" | "main"]) {
            parts.clear();
        }
        package.replace('-', "_")
    } else {
        let skip = if parts.first() == Some(&"src") { 2 } else { 1 };
        parts.drain(..skip.min(parts.len().saturating_sub(1)));
        parts.remove(0).replace('-', "_")
    };
    if matches!(parts.last(), Some(&"mod" | &"main")) {
        parts.pop();
    }
    std::iter::once(root)
        .chain(parts.into_iter().map(str::to_string))
        .collect()
}

/// Every absolute path a Rust import may mean when written in the module `own`.
pub(crate) fn rust_import_paths(own: &[String], module: &str) -> Vec<Vec<String>> {
    let segments: Vec<&str> = module.split("::").filter(|part| !part.is_empty()).collect();
    let extend = |base: &[String], rest: &[&str]| {
        base.iter()
            .cloned()
            .chain(rest.iter().map(|part| (*part).to_string()))
            .collect::<Vec<_>>()
    };
    match segments.as_slice() {
        ["crate", rest @ ..] => vec![extend(&own[..own.len().min(1)], rest)],
        ["self", rest @ ..] => vec![extend(own, rest)],
        ["super", ..] => {
            let ups = segments.iter().take_while(|part| **part == "super").count();
            [ups, ups - 1]
                .into_iter()
                .filter(|up| *up < own.len())
                .map(|up| extend(&own[..own.len() - up], &segments[ups..]))
                .collect()
        }
        _ => vec![extend(&[], &segments), extend(own, &segments)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import(module: &str, name: Option<&str>) -> Import {
        Import {
            kind: ImportKind::Named,
            module: module.into(),
            name: name.map(str::to_string),
            local: None,
            reexported: false,
            from: 0,
        }
    }

    #[test]
    fn script_paths_resolve_relative_aliased_and_index_modules() {
        let ts = CodeLanguage::TypeScript;
        let load = |module: &str, target: &str| {
            loads(ts, "web/src/pages/Home.tsx", &import(module, None), target)
        };
        assert!(load("./Side", "web/src/pages/Side.tsx"));
        assert!(load("../lib/util.js", "web/src/lib/util.ts"));
        assert!(load("../lib", "web/src/lib/index.ts"));
        assert!(load("@/lib/util", "web/src/lib/util.ts"));
        assert!(!load("./Side", "web/src/lib/Side.tsx"));
        assert!(!load("react", "web/src/react.ts"));
        assert!(!load("../../../../x", "x.ts"));
    }

    #[test]
    fn python_paths_resolve_packages_and_submodules() {
        let load = |module: &str, name: Option<&str>, target: &str| {
            loads(
                CodeLanguage::Python,
                "app/api/views.py",
                &import(module, name),
                target,
            )
        };
        assert!(load("app.core", Some("run"), "app/core.py"));
        assert!(load("app", Some("core"), "app/core.py"));
        assert!(load(".", Some("forms"), "app/api/forms.py"));
        assert!(load("..core", Some("run"), "app/core/__init__.py"));
        assert!(!load("..core", Some("run"), "app/api/core.py"));
    }

    #[test]
    fn rust_paths_follow_the_crate_layout() {
        let path = |relative: &str| rust_module_path("my-app", relative).join("::");
        assert_eq!(path("src/lib.rs"), "my_app");
        assert_eq!(path("src/a/mod.rs"), "my_app::a");
        assert_eq!(path("src/a/b.rs"), "my_app::a::b");
        assert_eq!(path("src/bin/tool.rs"), "tool");
        assert_eq!(path("tests/flow.rs"), "flow");
        assert_eq!(path("build.rs"), "build");
        let own = rust_module_path("my-app", "src/a/b.rs");
        assert_eq!(rust_import_paths(&own, "crate::c"), [["my_app", "c"]]);
        assert_eq!(
            rust_import_paths(&own, "super"),
            [vec!["my_app", "a"], vec!["my_app", "a", "b"]]
        );
    }
}
