//! Models that arrive in a folder and not over the network.

use std::path::{Path, PathBuf};

use super::hf::{
    hf_model_dir, looks_like_model_dir, resolve_revision, shards_complete, walk_files,
    MANAGED_REVISION_FILE,
};
use super::providers::EnvLookup;
use super::ModelRuntime;

/// Where the files of a model belong, if this application would use that revision of it.
fn place(home: &Path, repo: &str, revision: &str, env: EnvLookup<'_>) -> Result<PathBuf, String> {
    match resolve_revision(repo, env).revision {
        Some(expected) if expected != revision => Err(format!(
            "{repo} is expected at revision {expected}, and the folder holds {revision}"
        )),
        _ => Ok(hf_model_dir(home, repo, env)),
    }
}

/// Checks that a folder holds a whole model, and marks its revision.
pub fn finish(folder: &Path, repo: &str, revision: &str) -> Result<(), String> {
    let single = walk_files(folder).iter().any(|file| {
        file.extension()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("gguf"))
    });
    if !single && !(looks_like_model_dir(folder) && shards_complete(folder)) {
        return Err(format!("the files of {repo} are not a whole model"));
    }
    std::fs::write(folder.join(MANAGED_REVISION_FILE), revision)
        .map_err(|error| format!("{}: {error}", folder.display()))
}

/// The revision that was marked when a model arrived.
pub fn marked_revision(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(folder.join(MANAGED_REVISION_FILE)).ok()?;
    let revision = text.trim();
    super::hf::is_commit_sha(revision).then(|| revision.to_owned())
}

/// The files of an installed model, below its folder.
pub fn files_of(folder: &Path) -> Vec<PathBuf> {
    walk_files(folder)
        .into_iter()
        .filter_map(|file| file.strip_prefix(folder).map(Path::to_path_buf).ok())
        .filter(|file| {
            !file
                .components()
                .any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
        })
        .collect()
}

impl ModelRuntime {
    /// Where the files of a model belong, or why this application would not use them.
    pub fn place_of(&self, repo: &str, revision: &str) -> Result<PathBuf, String> {
        place(&self.config.home, repo, revision, &*self.config.env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_expected_revision_has_a_place() -> Result<(), String> {
        let (expected, other) = ("a".repeat(40), "b".repeat(40));
        let pinned = format!("org/model={expected}");
        let env =
            move |name: &str| (name == super::super::hf::HF_REVISIONS_ENV).then(|| pinned.clone());
        let home = Path::new("/home/u");
        let folder = place(home, "org/model", &expected, &env)?;
        assert!(folder.ends_with(format!("org__model/revisions/{expected}")));
        assert!(place(home, "org/model", &other, &env).is_err());
        assert!(place(home, "org/free", &other, &env)?.ends_with("org__free"));
        Ok(())
    }

    #[test]
    fn half_a_model_is_not_marked() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let revision = "c".repeat(40);
        std::fs::write(folder.path().join("config.json"), "{}")?;
        assert!(finish(folder.path(), "org/model", &revision).is_err());
        assert_eq!(marked_revision(folder.path()), None);
        std::fs::write(folder.path().join("model.gguf"), "x")?;
        assert_eq!(finish(folder.path(), "org/model", &revision), Ok(()));
        assert_eq!(marked_revision(folder.path()), Some(revision));
        assert_eq!(files_of(folder.path()).len(), 2);
        Ok(())
    }
}
