//! Finds the Python that runs the cells.

use std::path::{Path, PathBuf};

use lattice_pack_sdk::{PackError, PackResult};
use pack_confine::find_program;

pub struct Python {
    pub program: PathBuf,
    /// Folders of a Python that does not belong to the system.
    pub read: Vec<PathBuf>,
}

fn bad(message: &str) -> PackError {
    PackError::invalid(message).at("/python")
}

/// The folder of an environment, from the folder itself or from its Python.
fn environment(given: &Path) -> Option<PathBuf> {
    let holds =
        |folder: &Path| folder.join("pyvenv.cfg").is_file() || folder.join("conda-meta").is_dir();
    given
        .ancestors()
        .take(3)
        .find(|folder| holds(folder))
        .map(Path::to_path_buf)
}

/// A folder so wide that a cell allowed to read it could read the files of the user.
fn too_wide(folder: &Path) -> bool {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    folder.components().count() < 3 || home.is_some_and(|home| home.starts_with(folder))
}

/// Files that the library of the system's Python only links to, such as `sitecustomize.py`.
fn linked(program: &Path) -> Vec<PathBuf> {
    let Some((real, base)) = program.canonicalize().ok().and_then(|real| {
        let base = real.parent()?.parent()?.join("lib");
        Some((real.file_name()?.to_owned(), base))
    }) else {
        return Vec::new();
    };
    std::fs::read_dir(base.join(real))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_symlink()))
        .filter_map(|entry| entry.path().canonicalize().ok())
        .filter(|path| path.is_file())
        .collect()
}

impl Python {
    pub fn find(given: Option<&str>) -> PackResult<Self> {
        let Some(given) = given else {
            let program = find_program(&["python3", "python"]).ok_or_else(|| {
                PackError::unsupported("Python 3 is not installed where systems keep programs")
            })?;
            let read = linked(&program);
            return Ok(Self { program, read });
        };
        let given = Path::new(given);
        if !given.is_absolute() {
            return Err(bad("give the whole path of the environment"));
        }
        let folder = environment(given).ok_or_else(|| {
            bad("this is no Python environment: it has neither pyvenv.cfg nor conda-meta")
        })?;
        let folder = folder
            .canonicalize()
            .map_err(|_| bad("the environment cannot be read"))?;
        let programs: &[&str] = if cfg!(windows) {
            &["Scripts/python.exe", "python.exe"]
        } else {
            &["bin/python3", "bin/python"]
        };
        let program = programs
            .iter()
            .map(|name| folder.join(name))
            .find(|program| program.is_file())
            .ok_or_else(|| bad("the environment has no Python"))?;
        let mut read = vec![folder];
        if let Ok(real) = program.canonicalize() {
            let depth = if cfg!(windows) { 1 } else { 2 };
            if let Some(base) = real.ancestors().nth(depth) {
                if base.components().count() >= 3 {
                    read.push(base.to_path_buf());
                }
            }
        }
        if read.iter().any(|folder| too_wide(folder)) {
            return Err(bad(
                "the environment lies in a folder that holds more than Python",
            ));
        }
        Ok(Self { program, read })
    }
}
