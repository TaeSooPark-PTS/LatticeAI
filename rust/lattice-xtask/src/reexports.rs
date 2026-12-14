use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use syn::{Item, UseTree, Visibility};

use crate::layers::load_workspace_graph;

pub const ALLOWED: &[&str] = &[
    "lattice_harness_api::API_VERSION",
    "lattice_harness_api as api",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reexport {
    pub file: PathBuf,
    pub path: String,
}

fn flatten(tree: &UseTree, prefix: &str, out: &mut Vec<String>) {
    match tree {
        UseTree::Path(path) => {
            let next = format!("{prefix}{}::", path.ident);
            flatten(&path.tree, &next, out);
        }
        UseTree::Name(name) => out.push(format!("{prefix}{}", name.ident)),
        UseTree::Rename(rename) => {
            out.push(format!("{prefix}{} as {}", rename.ident, rename.rename));
        }
        UseTree::Glob(_) => out.push(format!("{prefix}*")),
        UseTree::Group(group) => {
            for item in &group.items {
                flatten(item, prefix, out);
            }
        }
    }
}

fn collect_items(items: &[Item], own: &str, out: &mut Vec<String>) {
    for item in items {
        match item {
            Item::Use(item_use) if matches!(item_use.vis, Visibility::Public(_)) => {
                let mut paths = Vec::new();
                flatten(&item_use.tree, "", &mut paths);
                for path in paths {
                    let root = path.split("::").next().unwrap_or_default();
                    let root = root.split(' ').next().unwrap_or_default();
                    if root.starts_with("lattice_") && root != own {
                        out.push(path);
                    }
                }
            }
            Item::Mod(module) => {
                if let Some((_, nested)) = &module.content {
                    collect_items(nested, own, out);
                }
            }
            _ => {}
        }
    }
}

pub fn cross_crate_reexports(source: &str, own: &str) -> Result<Vec<String>, String> {
    let file = syn::parse_file(source).map_err(|err| format!("parse error: {err}"))?;
    let mut out = Vec::new();
    collect_items(&file.items, own, &mut out);
    Ok(out)
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

pub fn scan(crates: &BTreeMap<String, PathBuf>) -> Result<Vec<Reexport>, String> {
    let mut found = Vec::new();
    for (name, dir) in crates {
        let own = name.replace('-', "_");
        let mut files = Vec::new();
        rust_files(&dir.join("src"), &mut files);
        files.sort();
        for file in files {
            let source = fs::read_to_string(&file)
                .map_err(|err| format!("failed to read {}: {err}", file.display()))?;
            let paths = cross_crate_reexports(&source, &own)
                .map_err(|err| format!("{}: {err}", file.display()))?;
            for path in paths {
                if !ALLOWED.contains(&path.as_str()) {
                    found.push(Reexport {
                        file: file.clone(),
                        path,
                    });
                }
            }
        }
    }
    Ok(found)
}

pub fn run(root: &Path) -> Result<(), String> {
    let graph = load_workspace_graph(root)?;
    let found = scan(&graph.manifests)?;
    if found.is_empty() {
        println!(
            "reexports: ok (no cross-crate `pub use lattice_*` beyond {} allowed)",
            ALLOWED.len()
        );
        return Ok(());
    }
    let lines: Vec<String> = found
        .iter()
        .map(|hit| {
            let shown = hit.file.strip_prefix(root).unwrap_or(&hit.file);
            format!("{}: pub use {}", shown.display(), hit.path)
        })
        .collect();
    Err(format!(
        "cross-crate re-exports are retired; import from the owning crate instead ({}):\n  {}",
        lines.len(),
        lines.join("\n  ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_public_cross_crate_reexports_only() {
        let source = "
            pub use lattice_base::redact::{redact, mask as hide};
            pub use lattice_search::*;
            pub(crate) use lattice_base::inference::worker;
            use lattice_base::paths;
            pub use lattice_self::inner;
            pub use crate::local::thing;
            pub use serde_json::Value;
        ";
        let found = cross_crate_reexports(source, "lattice_self").expect("parses");
        assert_eq!(
            found,
            vec![
                "lattice_base::redact::redact".to_string(),
                "lattice_base::redact::mask as hide".to_string(),
                "lattice_search::*".to_string(),
            ]
        );
    }

    #[test]
    fn descends_into_inline_modules() {
        let source = "mod outer { pub mod inner { pub use lattice_harness::sandbox; } }";
        let found = cross_crate_reexports(source, "lattice_chat").expect("parses");
        assert_eq!(found, vec!["lattice_harness::sandbox".to_string()]);
    }

    #[test]
    fn allowed_contract_reexports_are_recognized() {
        let source =
            "pub use lattice_harness_api::API_VERSION;\npub use lattice_harness_api as api;";
        let found = cross_crate_reexports(source, "lattice_ipc").expect("parses");
        assert!(found.iter().all(|path| ALLOWED.contains(&path.as_str())));
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn scan_reports_files_outside_the_allowlist() {
        let dir = std::env::temp_dir().join(format!("xtask-reexports-{}", std::process::id()));
        let src = dir.join("src");
        fs::create_dir_all(&src).expect("temp src");
        fs::write(
            src.join("lib.rs"),
            "pub use lattice_base::tokens;\npub use lattice_harness_api::API_VERSION;\n",
        )
        .expect("write lib");
        let mut crates = BTreeMap::new();
        crates.insert("lattice-demo".to_string(), dir.clone());
        let found = scan(&crates).expect("scan");
        fs::remove_dir_all(&dir).expect("cleanup");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "lattice_base::tokens");
    }

    #[test]
    fn unparsable_source_is_an_error() {
        assert!(cross_crate_reexports("pub use ;", "lattice_x").is_err());
    }
}
