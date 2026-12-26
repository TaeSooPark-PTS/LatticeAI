//! What this device may notice. Nothing before a person turned it on.

use std::path::Path;

use lattice_base::store::perception::{Source, LONGEST_HOURS};
use lattice_base::store::tables::state_files::OBSERVATION_SETTINGS;
use serde::{Deserialize, Serialize};

use super::super::devices::settings::write_private;

const MOST_EXCLUDED: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub screen: bool,
    pub clipboard: bool,
    pub terminal: bool,
    pub browser: bool,
    /// Whether the chat of an administrator may use noticed texts on this device.
    pub chat: bool,
    /// How long a noticed text stays.
    pub hours: u8,
    /// Applications and window titles that are never looked at, by a part of their name.
    pub excluded: Vec<String>,
    /// Proposes long-term memories from finished work while nobody needs the machine. This
    /// notices nothing new, and every proposal waits for a person.
    pub consolidate: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            screen: false,
            clipboard: false,
            terminal: false,
            browser: false,
            chat: false,
            hours: LONGEST_HOURS,
            excluded: Vec::new(),
            consolidate: true,
        }
    }
}

impl Settings {
    pub fn load(data_dir: &Path) -> Self {
        let Ok(bytes) = lattice_vault::files::read(data_dir.join(OBSERVATION_SETTINGS)) else {
            return Self::default();
        };
        serde_json::from_slice::<Self>(&bytes)
            .map(Self::checked)
            .unwrap_or_else(|error| {
                tracing::error!("the settings of what is noticed are not readable: {error}");
                Self::default()
            })
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_private(&data_dir.join(OBSERVATION_SETTINGS), &bytes)
    }

    /// Keeps the time within a day and tidies the names.
    pub fn checked(mut self) -> Self {
        self.hours = self.hours.clamp(1, LONGEST_HOURS);
        let mut names: Vec<String> = self
            .excluded
            .iter()
            .map(|name| name.trim().chars().take(100).collect::<String>())
            .filter(|name| !name.is_empty())
            .collect();
        names.sort();
        names.dedup();
        names.truncate(MOST_EXCLUDED);
        self.excluded = names;
        self
    }

    pub fn notices(&self, source: Source) -> bool {
        match source {
            Source::Screen => self.screen,
            Source::Clipboard => self.clipboard,
            Source::Terminal => self.terminal,
            Source::Browser => self.browser,
        }
    }

    /// Whether the person said that `name`, an application or a title, is off limits.
    pub fn excludes(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.excluded
            .iter()
            .any(|part| name.contains(&part.to_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_noticed_by_default_or_with_a_broken_file() {
        let folder = tempfile::tempdir().unwrap();
        let off = |settings: &Settings| Source::ALL.iter().all(|s| !settings.notices(*s));
        assert!(off(&Settings::load(folder.path())) && !Settings::default().chat);
        let on = Settings {
            screen: true,
            hours: 90,
            excluded: vec![" 은행 ".into(), String::new(), "은행".into()],
            ..Settings::default()
        };
        on.save(folder.path()).unwrap();
        let kept = Settings::load(folder.path());
        assert!(kept.screen && !kept.clipboard);
        assert_eq!((kept.hours, kept.excluded.len()), (24, 1));
        assert!(kept.excludes("우리은행 - Safari") && !kept.excludes("Safari"));
        std::fs::write(folder.path().join(OBSERVATION_SETTINGS), "{").unwrap();
        assert!(off(&Settings::load(folder.path())));
    }
}
