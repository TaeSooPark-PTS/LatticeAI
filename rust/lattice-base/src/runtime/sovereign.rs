//! The sovereign profile: this machine never reaches another one.
//!
//! Its administrator turns the profile on before the application starts, with an environment
//! variable or a file outside the data folder. It is read once, and nothing that runs later, a
//! signed policy included, turns it off.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// `offline` closes the outbound proxy. `sovereign` turns the whole profile on.
pub const NETWORK_MODE_ENV: &str = "LATTICEAI_NETWORK_MODE";

/// The profile is on where this file exists in [`machine_folder`], whatever it holds.
pub const PROFILE_FILE: &str = "sovereign";

/// What turned the profile on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetBy {
    Environment,
    AdministratorFile,
}

impl SetBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::AdministratorFile => "administrator_file",
        }
    }
}

/// Where the administrator of this machine keeps settings that its users cannot change.
pub fn machine_folder() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Library/Application Support/LatticeAI"))
    } else if cfg!(windows) {
        std::env::var_os("ProgramData").map(|root| PathBuf::from(root).join("LatticeAI"))
    } else {
        Some(PathBuf::from("/etc/latticeai"))
    }
}

fn read(mode: Option<&str>, folder: Option<&Path>) -> Option<SetBy> {
    let file = folder.is_some_and(|folder| {
        // WHY: a file that cannot be looked at must not open the network.
        folder.join(PROFILE_FILE).try_exists().unwrap_or(true)
    });
    if file {
        return Some(SetBy::AdministratorFile);
    }
    mode.is_some_and(|mode| mode.trim().eq_ignore_ascii_case(PROFILE_FILE))
        .then_some(SetBy::Environment)
}

/// What turned the profile on, or `None` on an ordinary machine.
pub fn profile() -> Option<SetBy> {
    static PROFILE: OnceLock<Option<SetBy>> = OnceLock::new();
    *PROFILE.get_or_init(|| {
        let mode = std::env::var(NETWORK_MODE_ENV).ok();
        read(mode.as_deref(), machine_folder().as_deref())
    })
}

/// Whether the profile is on.
pub fn is_on() -> bool {
    profile().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_and_the_variable_turn_it_on() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let here = Some(folder.path());
        for mode in [None, Some(""), Some("offline"), Some("local_only")] {
            assert_eq!(read(mode, here), None, "{mode:?}");
        }
        assert_eq!(read(Some(" Sovereign "), here), Some(SetBy::Environment));
        std::fs::write(folder.path().join(PROFILE_FILE), "")?;
        assert_eq!(
            read(Some("cloud_allowed"), here),
            Some(SetBy::AdministratorFile)
        );
        Ok(())
    }
}
