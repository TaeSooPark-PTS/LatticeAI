//! The repeatable steps that each person keeps.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_base::runtime::lock;
use lattice_base::store::tables::state_files::SCREEN_MACROS;
use lattice_control_core::semantic::SemanticMacro;
use serde::{Deserialize, Serialize};

use super::super::devices::settings::write_private;
use super::Failure;

pub const MOST_NAME: usize = 80;
const MOST_MACROS: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kept {
    pub id: String,
    pub made_ms: u64,
    pub ran_ms: Option<u64>,
    /// Whether the last run reached its end.
    pub finished: Option<bool>,
    #[serde(rename = "macro")]
    pub steps: SemanticMacro,
}

type All = BTreeMap<String, Vec<Kept>>;

pub struct Macros {
    path: PathBuf,
    writing: Mutex<()>,
}

fn now_ms() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(now.as_millis()).unwrap_or(u64::MAX)
}

impl Macros {
    pub fn in_folder(folder: &Path) -> Self {
        Self {
            path: folder.join(SCREEN_MACROS),
            writing: Mutex::default(),
        }
    }

    fn all(&self) -> Result<All, String> {
        match lattice_vault::files::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("the macros are not readable: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(All::new()),
            Err(error) => Err(error.to_string()),
        }
    }

    fn change<T>(&self, change: impl FnOnce(&mut All) -> T) -> Result<T, String> {
        let _writing = lock(&self.writing);
        let mut all = self.all()?;
        let result = change(&mut all);
        let bytes = serde_json::to_vec_pretty(&all).map_err(|error| error.to_string())?;
        write_private(&self.path, &bytes).map_err(|error| error.to_string())?;
        Ok(result)
    }

    pub fn of(&self, owner: &str) -> Result<Vec<Kept>, String> {
        Ok(self.all()?.remove(owner).unwrap_or_default())
    }

    pub fn one(&self, owner: &str, id: &str) -> Result<Option<Kept>, String> {
        Ok(self.of(owner)?.into_iter().find(|kept| kept.id == id))
    }

    /// Keeps a macro that was validated. One with the same name is replaced.
    pub(super) fn keep(&self, owner: &str, steps: SemanticMacro) -> Result<Kept, Failure> {
        if steps.name.chars().count() > MOST_NAME {
            return Err(Failure::invalid("the name is too long"));
        }
        let id = lattice_sync::random()
            .map(lattice_sync::hex_id)
            .map_err(|error| Failure::broken(error.to_string()))?;
        let kept = Kept {
            id,
            made_ms: now_ms(),
            ran_ms: None,
            finished: None,
            steps,
        };
        let new = kept.clone();
        self.change(|all| {
            let own = all.entry(owner.to_string()).or_default();
            own.retain(|old| old.steps.name != new.steps.name);
            let fits = own.len() < MOST_MACROS;
            if fits {
                own.push(new);
            }
            fits
        })
        .map_err(Failure::broken)?
        .then_some(kept)
        .ok_or_else(|| Failure::busy("there are too many macros; delete one first"))
    }

    pub fn forget(&self, owner: &str, id: &str) -> Result<bool, String> {
        self.change(|all| {
            let own = all.entry(owner.to_string()).or_default();
            let before = own.len();
            own.retain(|kept| kept.id != id);
            own.len() < before
        })
    }

    pub fn ran(&self, owner: &str, id: &str, finished: bool) -> Result<(), String> {
        self.change(|all| {
            let own = all.get_mut(owner).into_iter().flatten();
            for kept in own.filter(|kept| kept.id == id) {
                kept.ran_ms = Some(now_ms());
                kept.finished = Some(finished);
            }
        })
    }
}
