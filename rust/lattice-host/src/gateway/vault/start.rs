//! Opening a protected data folder, and finishing what was asked of it, before any store opens.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use lattice_auth::audit_sqlite::while_closed;
use lattice_base::pytime::now_iso;
use lattice_base::store::sealed;
use lattice_vault::{registry, Intent, Vault, VaultError};

use super::erase;

/// The folders whose files were already looked through in this process, with what went wrong.
static LOOKED_THROUGH: Mutex<BTreeMap<PathBuf, Option<String>>> = Mutex::new(BTreeMap::new());

fn looked_through() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Option<String>>> {
    LOOKED_THROUGH
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// What kept files of `root` in their old form at the last start.
pub fn problem(root: &Path) -> Option<String> {
    looked_through().get(root).cloned().flatten()
}

/// Has the next [`prepare`] look through the files of `root` again.
pub fn look_again(root: &Path) {
    looked_through().remove(root);
}

/// The vault of `root` in this process, opened with the key of this device when that was not done.
pub fn unlock(root: &Path) -> Result<Option<Arc<Vault>>, VaultError> {
    if !Vault::exists(root) {
        return Ok(None);
    }
    if let Some(vault) = opened(root) {
        return Ok(Some(vault));
    }
    keep_out_of_core_files();
    Ok(Some(publish(Vault::open_on_device(root)?)))
}

/// The vault of `root` when it is open in this process.
pub fn opened(root: &Path) -> Option<Arc<Vault>> {
    registry::open_for(&root.join(lattice_vault::KEY_FOLDER))
}

/// Gives the keys to every store of this process.
pub fn publish(vault: Vault) -> Arc<Vault> {
    let vault = Arc::new(vault);
    registry::publish(&vault);
    vault
}

pub fn keep_out_of_core_files() {
    if !lattice_sys::disable_core_dumps() {
        tracing::warn!("this system may write the memory of this process to a core file");
    }
}

/// Opens `root` and moves its files to the form that was asked for. Run it before any store opens.
///
/// A file that cannot be moved keeps its old form and stays usable. [`problem`] says why, and the
/// next start tries again.
pub fn prepare(root: &Path) -> Result<(), VaultError> {
    if let Some(vault) = unlock(root)? {
        if !looked_through().contains_key(root) {
            erase::carry_on(&vault, false);
        }
        settle(&vault);
        erase::conclude(&vault);
        if super::backups::finish_restore(&vault) && erase::carry_on(&vault, true) {
            settle(&vault);
            erase::conclude(&vault);
        }
    }
    Ok(())
}

/// Moves every file of an opened folder to the form that its key file asks for.
pub fn settle(vault: &Vault) {
    let root = vault.root().to_path_buf();
    let intent = vault.intent();
    if intent == Intent::Protect && looked_through().contains_key(&root) {
        return;
    }
    let moved = while_closed(&root, || move_files(vault));
    let outcome = moved.and_then(|()| match intent {
        Intent::Protect => Ok(()),
        Intent::ChangeKey => vault
            .finish_key_change()
            .map(|dropped| tracing::info!(dropped, "old data keys are destroyed"))
            .map_err(|error| error.to_string()),
        Intent::Remove => vault
            .remove()
            .map(|()| {
                registry::withdraw(&root);
                tracing::info!("the data folder is no longer encrypted");
            })
            .map_err(|error| error.to_string()),
    });
    if let Err(problem) = &outcome {
        tracing::error!("some files keep their old form: {problem}");
    }
    looked_through().insert(root, outcome.err());
}

fn move_files(vault: &Vault) -> Result<(), String> {
    let mut problems = Vec::new();
    match sealed::convert_all(vault) {
        Ok(moved) => {
            tracing::info!(changed = moved.changed, "databases moved to the asked form");
            problems.extend(moved.failed.into_iter().map(|(path, reason)| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                format!("{name}: {reason}")
            }));
        }
        Err(error) => problems.push(error.to_string()),
    }
    match lattice_vault::files::convert_all(vault) {
        Ok(changed) => tracing::info!(changed, "files moved to the asked form"),
        Err(error) => problems.push(error.to_string()),
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// Opens a locked folder with what a person gave, and lets this device open it from now on.
pub fn open_by_hand(
    root: &Path,
    open: impl FnOnce(&Path) -> Result<Vault, VaultError>,
) -> Result<Arc<Vault>, VaultError> {
    keep_out_of_core_files();
    let vault = open(root)?;
    // WHY: the person is in, so a keystore that takes no key must not send them back to the door.
    if let Err(error) = vault.trust_this_device(&now_iso()) {
        tracing::warn!("this device will ask again at the next start: {error}");
    }
    Ok(publish(vault))
}
