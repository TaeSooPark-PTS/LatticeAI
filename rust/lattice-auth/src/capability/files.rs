use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::Refusal;

/// A file or folder, with everything below it, named by the place it really is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PathRoot(String);

impl PathRoot {
    /// Follows links in `path` first. The root of a disk is refused.
    pub fn new(path: &Path) -> Result<Self, Refusal> {
        Self::from_real(&resolve(path)?)
    }

    fn from_real(path: &Path) -> Result<Self, Refusal> {
        if path.parent().is_none() {
            return Err(Refusal::Scope);
        }
        path.to_str()
            .map(|text| Self(text.to_owned()))
            .ok_or(Refusal::Path)
    }

    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }

    pub(super) fn holds(&self, real: &Path) -> bool {
        real.starts_with(self.as_path())
    }
}

impl TryFrom<String> for PathRoot {
    type Error = Refusal;

    fn try_from(text: String) -> Result<Self, Refusal> {
        let plain = plain(Path::new(&text))?;
        if plain.as_os_str() != text.as_str() {
            return Err(Refusal::Path);
        }
        Self::from_real(&plain)
    }
}

impl From<PathRoot> for String {
    fn from(root: PathRoot) -> Self {
        root.0
    }
}

fn plain(path: &Path) -> Result<PathBuf, Refusal> {
    if !path.is_absolute() {
        return Err(Refusal::Path);
    }
    path.components()
        .map(|part| match part {
            Component::ParentDir | Component::CurDir => Err(Refusal::Path),
            Component::Normal(name) if cfg!(windows) && name.to_string_lossy().contains(':') => {
                Err(Refusal::Path)
            }
            kept => Ok(kept),
        })
        .collect()
}

/// The place `path` leads to once every link on the way is followed.
///
/// The last parts may not exist yet. A link that leads nowhere is refused, because creating a
/// file through it would land wherever it points.
pub(super) fn resolve(path: &Path) -> Result<PathBuf, Refusal> {
    let clean = plain(path)?;
    let mut missing = Vec::new();
    let mut here = clean.as_path();
    loop {
        match std::fs::symlink_metadata(here) {
            Ok(_) => break,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                missing.push(here.file_name().ok_or(Refusal::Path)?);
                here = here.parent().ok_or(Refusal::Path)?;
            }
            Err(_) => return Err(Refusal::Path),
        }
    }
    let mut real = std::fs::canonicalize(here).map_err(|_| Refusal::Path)?;
    if !missing.is_empty() && !real.is_dir() {
        return Err(Refusal::Path);
    }
    real.extend(missing.into_iter().rev());
    Ok(real)
}
