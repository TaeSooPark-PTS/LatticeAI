use std::path::{Path, PathBuf};

use super::fit_planner::{select_gguf_for_budget, GgufCandidate};
use super::hf::{
    hf_model_dir, is_auxiliary_gguf, is_lora_path, managed_revision_matches, resolve_revision,
    walk_files,
};
use super::providers::EnvLookup;

const DFLASH_PREFIX: &str = "dflash-";
const MMPROJ_PREFIX: &str = "mmproj-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GgufSelection {
    pub primary: PathBuf,
    pub mmproj: Option<PathBuf>,
    pub dflash: Option<PathBuf>,
    pub lora: Option<PathBuf>,
}

fn lower_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn ggufs(dir: &Path) -> Vec<PathBuf> {
    walk_files(dir)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "gguf"))
        .collect()
}

fn primary_candidates(ggufs: &[PathBuf]) -> Vec<&PathBuf> {
    ggufs
        .iter()
        .filter(|path| !is_auxiliary_gguf(&lower_name(path)) && !is_lora_path(path))
        .collect()
}

pub fn companion_lora(dir: &Path) -> Option<PathBuf> {
    walk_files(dir).into_iter().find(|path| is_lora_path(path))
}

pub fn companion_dflash(dir: &Path, primary: &Path) -> Option<PathBuf> {
    let drafters: Vec<PathBuf> = ggufs(dir)
        .into_iter()
        .filter(|path| lower_name(path).starts_with(DFLASH_PREFIX))
        .collect();
    let exact = format!("{DFLASH_PREFIX}{}", lower_name(primary));
    if let Some(found) = drafters.iter().find(|path| lower_name(path) == exact) {
        return Some(found.clone());
    }
    match drafters.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

pub fn select_gguf_bundle_for_budget(dir: &Path, budget_bytes: u64) -> Option<GgufSelection> {
    if dir.is_file() {
        let is_gguf = dir
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"));
        if !is_gguf {
            return None;
        }
        let primary = dir.to_path_buf();
        let parent = dir.parent();
        let siblings = parent.map(ggufs).unwrap_or_default();
        let mmproj = siblings
            .iter()
            .find(|path| lower_name(path).starts_with(MMPROJ_PREFIX))
            .cloned();
        let dflash = parent.and_then(|p| companion_dflash(p, &primary));
        let lora = parent.and_then(companion_lora);
        return Some(GgufSelection {
            primary,
            mmproj,
            dflash,
            lora,
        });
    }
    let all = ggufs(dir);
    let primary = primary_candidates(&all);
    let candidates: Vec<GgufCandidate> = primary
        .iter()
        .map(|path| GgufCandidate {
            filename: lower_name(path),
            size_bytes: std::fs::metadata(path)
                .ok()
                .map(|meta| meta.len())
                .filter(|&len| len > 0),
        })
        .collect();
    let chosen_name = select_gguf_for_budget(&candidates, budget_bytes)
        .map(|candidate| candidate.filename.as_str());
    let chosen = chosen_name
        .and_then(|target| primary.iter().find(|path| lower_name(path) == target))
        .or_else(|| primary.first())
        .map(|path| (*path).clone())?;
    let mmproj = all
        .iter()
        .find(|path| lower_name(path).starts_with(MMPROJ_PREFIX))
        .cloned();
    let dflash = companion_dflash(dir, &chosen);
    Some(GgufSelection {
        primary: chosen,
        mmproj,
        dflash,
        lora: companion_lora(dir),
    })
}

pub fn preferred_gguf(dir: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    preferred_gguf_for_budget(dir, 0)
}

pub fn preferred_gguf_for_budget(
    dir: &Path,
    budget_bytes: u64,
) -> Option<(PathBuf, Option<PathBuf>)> {
    select_gguf_bundle_for_budget(dir, budget_bytes)
        .map(|selection| (selection.primary, selection.mmproj))
}

pub fn installed_llamacpp_dir(home: &Path, repo_id: &str, env: EnvLookup<'_>) -> Option<PathBuf> {
    let explicit = PathBuf::from(repo_id);
    if explicit.is_absolute() && (explicit.is_dir() || explicit.is_file()) {
        return Some(explicit);
    }
    let request = resolve_revision(repo_id, env);
    let managed = hf_model_dir(home, repo_id, env);
    let ready = managed.is_dir()
        && managed_revision_matches(&managed, &request)
        && !primary_candidates(&ggufs(&managed)).is_empty();
    ready.then_some(managed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str, bytes: usize) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, vec![0u8; bytes]).expect("write");
        path
    }

    #[test]
    fn bundles_pair_the_exact_dflash_drafter_mmproj_and_lora() {
        let dir = tempfile::tempdir().expect("dir");
        let primary = touch(dir.path(), "Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf", 64);
        let drafter = touch(dir.path(), "dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf", 8);
        touch(dir.path(), "dflash-Other-Q8_0.gguf", 8);
        let mmproj = touch(dir.path(), "mmproj-Muse-Glimmer-1.5-30B-INT4.gguf", 4);
        let selection = select_gguf_bundle_for_budget(dir.path(), 0).expect("selection");
        assert_eq!(selection.primary, primary);
        assert_eq!(selection.dflash, Some(drafter));
        assert_eq!(selection.mmproj, Some(mmproj.clone()));
        assert_eq!(selection.lora, None);
        assert_eq!(
            preferred_gguf_for_budget(dir.path(), 0),
            Some((selection.primary.clone(), Some(mmproj)))
        );
    }

    #[test]
    fn a_unique_drafter_pairs_and_ambiguous_drafters_do_not() {
        let dir = tempfile::tempdir().expect("dir");
        let primary = touch(dir.path(), "model-Q4_K_M.gguf", 64);
        assert_eq!(companion_dflash(dir.path(), &primary), None);
        let only = touch(dir.path(), "dflash-draft.gguf", 8);
        assert_eq!(companion_dflash(dir.path(), &primary), Some(only));
        touch(dir.path(), "dflash-second.gguf", 8);
        assert_eq!(companion_dflash(dir.path(), &primary), None);
        let selection = select_gguf_bundle_for_budget(dir.path(), 0).expect("selection");
        assert_eq!(selection.primary, primary);
        assert_eq!(selection.dflash, None);
    }

    #[test]
    fn installed_directories_need_a_primary_gguf_and_never_hash_weights() {
        let dir = tempfile::tempdir().expect("dir");
        let none = |_: &str| None;
        assert_eq!(
            installed_llamacpp_dir(dir.path(), "acme/missing-GGUF", &none),
            None
        );
        let explicit = dir.path().join("explicit");
        std::fs::create_dir_all(&explicit).expect("dir");
        assert_eq!(
            installed_llamacpp_dir(dir.path(), &explicit.to_string_lossy(), &none),
            Some(explicit)
        );
        let managed = hf_model_dir(dir.path(), "acme/tiny-GGUF", &none);
        std::fs::create_dir_all(&managed).expect("managed");
        touch(&managed, "mmproj-tiny.gguf", 4);
        assert_eq!(
            installed_llamacpp_dir(dir.path(), "acme/tiny-GGUF", &none),
            None
        );
        touch(&managed, "tiny-Q4_K_M.gguf", 4);
        assert_eq!(
            installed_llamacpp_dir(dir.path(), "acme/tiny-GGUF", &none),
            Some(managed)
        );
    }

    #[test]
    fn direct_gguf_file_selects_itself_and_sibling_companions() {
        let dir = tempfile::tempdir().expect("dir");
        let primary = touch(dir.path(), "solo-Q4_K_M.gguf", 64);
        let mmproj = touch(dir.path(), "mmproj-solo-f16.gguf", 8);
        let dflash = touch(dir.path(), "dflash-solo-Q4_K_M.gguf", 8);
        let selection = select_gguf_bundle_for_budget(&primary, 0).expect("file bundle");
        assert_eq!(selection.primary, primary);
        assert_eq!(selection.mmproj, Some(mmproj));
        assert_eq!(selection.dflash, Some(dflash));
    }
}
