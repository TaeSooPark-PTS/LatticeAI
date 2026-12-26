//! Which data folders are open in this process.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::keyfile;
use crate::Vault;

static OPEN: RwLock<Vec<(PathBuf, Arc<Vault>)>> = RwLock::new(Vec::new());

/// How the folder that holds a path is protected.
#[derive(Clone, Debug)]
pub enum Protection {
    None,
    /// The folder has a key file and nothing opened it here.
    Locked(PathBuf),
    Open(Arc<Vault>),
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Makes the keys of an opened data folder available to every store of this process.
pub fn publish(vault: &Arc<Vault>) {
    let mut roots = vec![absolute(vault.root())];
    if let Ok(real) = vault.root().canonicalize() {
        if real != roots[0] {
            roots.push(real);
        }
    }
    let mut open = OPEN
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    open.retain(|(root, _)| !roots.contains(root));
    open.extend(roots.into_iter().map(|root| (root, Arc::clone(vault))));
}

/// Forgets the keys of `root` in this process.
pub fn withdraw(root: &Path) {
    let root = absolute(root);
    let real = root.canonicalize().ok();
    OPEN.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(open, _)| *open != root && Some(open) != real.as_ref());
}

/// The keys for `path`, when it lies in a folder that is open.
pub fn open_for(path: &Path) -> Option<Arc<Vault>> {
    let open = OPEN
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if open.is_empty() {
        return None;
    }
    let path = absolute(path);
    open.iter()
        .find(|(root, _)| path.starts_with(root))
        .map(|(_, vault)| Arc::clone(vault))
}

/// Where `path` lies below `root`, whether or not either of them names a link.
pub(crate) fn relative_to(root: &Path, path: &Path) -> Option<PathBuf> {
    let path = absolute(path);
    let below = |root: &Path| path.strip_prefix(root).ok().map(Path::to_path_buf);
    below(&absolute(root)).or_else(|| below(&root.canonicalize().ok()?))
}

/// The key that sealed content at `path` names, from any folder that is open in this process.
pub(crate) fn key_named(path: &Path, id: crate::secret::KeyId) -> Option<crate::Key> {
    let near = open_for(path);
    let open = OPEN
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    near.iter()
        .chain(open.iter().map(|(_, vault)| vault))
        .find_map(|vault| vault.key_named(id).ok())
}

/// How `path` is protected. It looks for a key file in the folders above the path.
pub fn protection_of(path: &Path) -> Protection {
    if let Some(vault) = open_for(path) {
        return Protection::Open(vault);
    }
    absolute(path)
        .ancestors()
        .skip(1)
        .find(|folder| keyfile::path(folder).is_file())
        .map_or(Protection::None, |root| {
            Protection::Locked(root.to_path_buf())
        })
}

/// The database key that `salt` names, from any folder that is open in this process.
///
/// A copy that was moved out of its folder still opens this way.
pub fn database_key(path: &Path, salt: &[u8; 16]) -> Option<crate::Key> {
    let near = open_for(path);
    let open = OPEN
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    near.iter()
        .chain(open.iter().map(|(_, vault)| vault))
        .find_map(|vault| vault.database_key(salt).ok())
}
