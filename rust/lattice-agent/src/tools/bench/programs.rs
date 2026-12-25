//! Finds the interpreters, and what of them a sandbox has to be able to read.

use std::path::{Path, PathBuf};

const FIRST: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
const PACKAGE_PREFIXES: [&str; 2] = ["/opt/homebrew", "/usr/local"];
const PACKAGE_PARTS: [&str; 4] = ["Cellar", "bin", "lib", "opt"];
const PREFIX_PARTS: [&str; 4] = ["Resources", "lib", "lib64", "libexec"];

/// An installed interpreter, by its real path.
#[derive(Debug, Clone)]
pub(super) struct Program {
    path: PathBuf,
}

impl Program {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn search_path(&self) -> String {
        let own = self.path.parent().map(super::text).unwrap_or_default();
        let separator = if cfg!(windows) { ";" } else { ":" };
        [own.as_str(), "/usr/bin", "/bin"].join(separator)
    }

    pub(super) fn read_roots(&self) -> Vec<String> {
        let Some(own) = self.path.parent() else {
            return Vec::new();
        };
        let mut roots = vec![own.to_path_buf()];
        for prefix in PACKAGE_PREFIXES.map(Path::new) {
            if self.path.starts_with(prefix) {
                roots.extend(PACKAGE_PARTS.map(|part| prefix.join(part)));
            }
        }
        if let Some(prefix) = own.parent() {
            roots.push(prefix.join("Python"));
            roots.extend(PREFIX_PARTS.map(|part| prefix.join(part)));
        }
        roots.retain(|root| root.exists());
        roots.iter().map(|root| super::text(root)).collect()
    }
}

/// A program outside the workspace, so that a project cannot bring its own.
fn find(name: &str, workspace: &Path) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let workspace = workspace.canonicalize().ok()?;
    FIRST
        .iter()
        .map(PathBuf::from)
        .chain(std::env::split_paths(&path))
        .filter(|folder| folder.is_absolute())
        .filter_map(|folder| folder.join(&file).canonicalize().ok())
        .find(|found| found.is_file() && !found.starts_with(&workspace))
}

pub(super) fn node(workspace: &Path) -> Option<Program> {
    find("node", workspace).map(|path| Program { path })
}

pub(super) fn python(workspace: &Path) -> Option<Program> {
    let name = if cfg!(windows) { "python" } else { "python3" };
    find(name, workspace).map(|path| Program { path })
}

/// Node and the script of npm that belongs to it.
pub(super) fn npm(workspace: &Path) -> Option<(Program, PathBuf)> {
    let node = node(workspace)?;
    let own = node.path.parent()?;
    let script = Path::new("node_modules/npm/bin/npm-cli.js");
    let beside = [
        own.parent().map(|prefix| prefix.join("lib").join(script)),
        Some(own.join(script)),
        Some(Path::new("/opt/homebrew/lib").join(script)),
        Some(Path::new("/usr/local/lib").join(script)),
        Some(PathBuf::from("/usr/share/nodejs/npm/bin/npm-cli.js")),
    ];
    let npm = beside
        .into_iter()
        .flatten()
        .find_map(|path| path.canonicalize().ok())?;
    Some((node, npm))
}
