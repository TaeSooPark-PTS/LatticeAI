//! Finds the packs of this workspace: `wasm/`, `native/`, and `labs/` for experimental ones.

use std::path::{Path, PathBuf};

use protocol::manifest::{Manifest, PackKind};

use crate::Result;

/// Crate of a pack: `wasm/<id>/pack` holds the crate `<id>-pack`.
pub fn crate_name(id: &str) -> String {
    format!("{id}-pack")
}

/// A pack and its folder.
#[derive(Debug, Clone)]
pub struct Pack {
    pub folder: PathBuf,
    pub manifest: Manifest,
}

/// Folder of the packs that still have to prove their worth, whatever their kind.
pub const LABS: &str = "labs";

/// All folders that hold packs.
pub const FOLDERS: [&str; 3] = ["wasm", "native", LABS];

/// Folder where a pack belongs.
pub fn home(manifest: &Manifest) -> &'static str {
    if manifest.labs {
        LABS
    } else {
        kind_folder(manifest.kind)
    }
}

/// Folder that holds the packs of a kind.
pub fn kind_folder(kind: PackKind) -> &'static str {
    match kind {
        PackKind::Wasm => "wasm",
        PackKind::Native => "native",
    }
}

/// Walks up to the `plugins` workspace.
pub fn find_root(start: &Path) -> Result<PathBuf> {
    start
        .ancestors()
        .find(|folder| folder.join("protocol/wit/plugin.wit").is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| "run this inside the `plugins` folder".into())
}

/// All packs, by kind and then by name. A folder without `pack/` is a library that no pack uses
/// yet, and is left alone.
pub fn packs(root: &Path) -> Result<Vec<Pack>> {
    let mut found = Vec::new();
    for name in FOLDERS {
        let folder = root.join(name);
        if name == LABS && !folder.is_dir() {
            continue;
        }
        let mut folders: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?
            .filter_map(|entry| entry.ok().map(|entry| entry.path().join("pack")))
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        for folder in folders {
            found.push(load(&folder, name)?);
        }
    }
    Ok(found)
}

/// The packs with these names, or all of them when no name is given.
pub fn select(root: &Path, ids: &[String]) -> Result<Vec<Pack>> {
    let all = packs(root)?;
    if ids.is_empty() {
        return Ok(all);
    }
    ids.iter()
        .map(|id| {
            all.iter()
                .find(|pack| pack.manifest.id == *id)
                .cloned()
                .ok_or_else(|| format!("there is no pack `{id}`"))
        })
        .collect()
}

/// Reads the pack in a folder below `place`, one of [`FOLDERS`].
pub fn load(folder: &Path, place: &str) -> Result<Pack> {
    let path = folder.join("pack.json");
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest =
        Manifest::parse(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    if home(&manifest) != place {
        return Err(format!(
            "{}: this pack belongs in `{}/`",
            path.display(),
            home(&manifest)
        ));
    }
    let name = folder
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str());
    if name != Some(manifest.id.as_str()) {
        return Err(format!(
            "{}: the folder above `pack` must be named `{}`",
            path.display(),
            manifest.id
        ));
    }
    Ok(Pack {
        folder: folder.to_path_buf(),
        manifest,
    })
}
