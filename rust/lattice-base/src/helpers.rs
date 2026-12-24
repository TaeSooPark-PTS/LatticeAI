//! Where the programs lie that are installed together with this one.

use std::path::{Path, PathBuf};

/// The helper `name`, without its extension, or nothing when it is not installed.
///
/// The command line installs helpers beside the host. The desktop app keeps them in a folder of
/// its own, so that signing the app does not change them.
pub fn find(name: &str) -> Option<PathBuf> {
    find_from(&std::env::current_exe().ok()?, name)
}

fn find_from(own: &Path, name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let beside = own.parent()?;
    let bundled = beside.join("helpers");
    let resources = beside.parent().map(|up| up.join("Resources/helpers"));
    [Some(beside.to_path_buf()), Some(bundled), resources]
        .into_iter()
        .flatten()
        .map(|folder| folder.join(&file))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_is_found_beside_the_program_or_in_the_bundle() {
        let folder = tempfile::tempdir().expect("folder");
        let own = folder.path().join("Contents/MacOS/app");
        let file = format!("tool{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(find_from(&own, "tool"), None);
        for place in [
            "Contents/Resources/helpers",
            "Contents/MacOS/helpers",
            "Contents/MacOS",
        ] {
            let place = folder.path().join(place);
            std::fs::create_dir_all(&place).expect("place");
            std::fs::write(place.join(&file), "x").expect("write");
            assert_eq!(find_from(&own, "tool"), Some(place.join(&file)));
        }
    }
}
