//! What this application remembers between two starts.

use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::i18n::Language;
use crate::routes::Route;
use crate::window::Place;

const FILE: &str = "native-ui.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shade {
    #[default]
    Dark,
    Light,
}

impl Shade {
    pub const fn other(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Nothing here is precious: a file that cannot be read counts as a first start.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub language: Language,
    pub route: Route,
    pub place: Option<Place>,
    pub shade: Shade,
}

impl Prefs {
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        lattice_auth::atomic::ensure_private_dir(dir);
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.persist(dir.join(FILE)).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_finds_the_window_and_damage_is_harmless() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
        let prefs = Prefs {
            language: Language::English,
            route: Route::Memory,
            place: Some(Place {
                position: Some((10.0, 20.0)),
                size: (1300.0, 800.0),
                maximized: true,
            }),
            shade: Shade::Light,
        };
        prefs.save(dir.path()).unwrap();
        assert_eq!(Prefs::load(dir.path()), prefs);
        std::fs::write(dir.path().join(FILE), b"{").unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
    }
}
