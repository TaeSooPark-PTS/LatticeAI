//! Installed packs and skills on disk.
//!
//! ```text
//! packs/<id>/versions/<digest>/        the files of one version
//! packs/<id>/versions/<digest>.head    its signed statement
//! packs/<id>/current, previous         digests
//! skills/...                           the same
//! pack-registry.bin                    see [`crate::registry`]
//! transparency.json                    what this device saw of the logs
//! staging/                             unfinished work, emptied at start
//! ```
//!
//! A version becomes visible by replacing `current`, so an interruption leaves the old version or
//! the new one, never a mixture. `registry.stale` exists while the registry may lag behind; the
//! next start then checks every pack again and writes a new registry.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::bundle::{join, verify_folder, BundleKind, Head, VerifiedBundle, PACK_FILE};
use crate::checksum::{damaged, unsuitable, BundleError, BundleResult, Checksum};
use crate::daemon::Component;
use crate::manifest::Manifest;
use crate::registry::{compile, Descriptor, Installed, Registry};
use crate::signature::KeyRing;
use crate::transparency::{Checkpoint, Witness};

const REGISTRY: &str = "pack-registry.bin";
const STALE: &str = "registry.stale";
const WITNESS: &str = "transparency.json";
const LOCK: &str = "install.lock";
const STAGING: &str = "staging";
const VERSIONS: &str = "versions";
const CURRENT: &str = "current";
const PREVIOUS: &str = "previous";
const HEAD: &str = "head";

/// What the store needs to know about this computer.
#[derive(Debug, Clone)]
pub struct Place {
    pub root: PathBuf,
    /// Secret of this installation, for the HMAC of the registry.
    pub key: [u8; 32],
    /// Rust target triple, which selects the program of a native pack.
    pub target: String,
}

/// What an installation did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub kind: BundleKind,
    pub id: String,
    pub version: String,
    pub digest: Checksum,
    pub publisher: String,
    /// The version that this one replaced.
    pub replaced: Option<Checksum>,
}

pub struct PackStore {
    place: Place,
    registry: Registry,
    next: AtomicU64,
}

fn folder_of(kind: BundleKind) -> &'static str {
    match kind {
        BundleKind::Pack => "packs",
        BundleKind::Skill => "skills",
    }
}

fn private_folder(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Makes a finished rename survive a power failure, where the system can do that.
fn sync_folder(path: &Path) -> std::io::Result<()> {
    if cfg!(unix) {
        File::open(path)?.sync_all()?;
    }
    Ok(())
}

fn ignore_missing(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn numbers(version: &str) -> Vec<u32> {
    version
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

impl PackStore {
    /// Opens the store. A registry that is missing, damaged or behind is made again from the
    /// signed packs on disk.
    pub fn open(place: Place, keys: &dyn KeyRing) -> BundleResult<Self> {
        for folder in ["", "packs", "skills"] {
            private_folder(&place.root.join(folder))?;
        }
        let mut store = Self {
            place,
            registry: Registry::empty(),
            next: AtomicU64::new(0),
        };
        if !store.path(STALE).exists() {
            if let Ok(registry) = Registry::open(&store.path(REGISTRY), &store.place.key) {
                store.registry = registry;
                return Ok(store);
            }
        }
        let _lock = store.lock()?;
        store.rebuild(keys)?;
        Ok(store)
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    fn path(&self, name: &str) -> PathBuf {
        self.place.root.join(name)
    }

    fn home(&self, kind: BundleKind, id: &str) -> PathBuf {
        self.path(folder_of(kind)).join(id)
    }

    /// Folder with the files of an installed pack.
    pub fn folder(&self, pack: &Descriptor<'_>) -> PathBuf {
        self.home(BundleKind::Pack, pack.id())
            .join(VERSIONS)
            .join(pack.digest().to_string())
    }

    /// Program of an installed pack, for [`crate::client::PluginHost`].
    pub fn component(&self, pack: &Descriptor<'_>) -> Component {
        Component {
            path: join(&self.folder(pack), pack.entry()),
            sha256: pack.entry_sha256().to_string(),
        }
    }

    /// Only one program changes the store at a time. The lock ends with the file.
    fn lock(&self) -> BundleResult<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path(LOCK))?;
        file.lock()?;
        Ok(file)
    }

    fn unfinished(&self) -> std::io::Result<PathBuf> {
        let staging = self.path(STAGING);
        private_folder(&staging)?;
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        Ok(staging.join(format!("{}-{number}", std::process::id())))
    }

    /// Replaces a small file in one step.
    fn replace(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let partial = self.unfinished()?;
        let written = File::create(&partial).and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        });
        written.and_then(|()| std::fs::rename(&partial, path))?;
        path.parent().map_or(Ok(()), sync_folder)
    }

    fn pointer(home: &Path, name: &str) -> BundleResult<Option<Checksum>> {
        match std::fs::read_to_string(home.join(name)) {
            Ok(text) => match Checksum::parse(text.trim_end()) {
                Some(digest) => Ok(Some(digest)),
                None => damaged(format!("`{name}` is unreadable")),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn set_pointer(&self, home: &Path, name: &str, digest: Option<&Checksum>) -> BundleResult {
        match digest {
            Some(digest) => self.replace(&home.join(name), format!("{digest}\n").as_bytes())?,
            None => ignore_missing(std::fs::remove_file(home.join(name)))?,
        }
        Ok(())
    }

    fn head(home: &Path, digest: &Checksum) -> BundleResult<Head> {
        let head = Head::parse(&std::fs::read(
            home.join(VERSIONS).join(format!("{digest}.{HEAD}")),
        )?)?;
        if head.digest() != *digest {
            return damaged("the signed statement belongs to another version");
        }
        Ok(head)
    }

    /// Checks signature, trust and every file of one version on disk.
    fn check_version(
        &self,
        kind: BundleKind,
        id: &str,
        digest: &Checksum,
        keys: &dyn KeyRing,
    ) -> BundleResult<(Head, String)> {
        let home = self.home(kind, id);
        let head = Self::head(&home, digest)?;
        if head.statement().kind != kind || head.statement().id != id {
            return damaged("the signed statement belongs to something else");
        }
        let publisher = head.verify(keys)?;
        verify_folder(&home.join(VERSIONS).join(digest.to_string()), &head)?;
        Ok((head, publisher))
    }

    fn describe(&self, folder: &Path, head: &Head, publisher: String) -> BundleResult<Installed> {
        let json = std::fs::read_to_string(folder.join(PACK_FILE))?;
        let manifest = Manifest::parse(json.as_bytes())
            .map_err(|error| BundleError::Damaged(error.message))?;
        let entry = manifest.entry(&self.place.target);
        let Some(file) = head.statement().file(&entry) else {
            return unsuitable(format!(
                "{} has no program for {}",
                manifest.id, self.place.target
            ));
        };
        Ok(Installed {
            entry_sha256: file.sha256,
            digest: head.digest(),
            manifest_json: json,
            manifest,
            entry,
            publisher,
        })
    }

    /// Installs a bundle, or updates to it.
    ///
    /// An older version than the current one is refused unless `older` allows it, because an
    /// attacker could otherwise bring back a version with a known hole.
    pub fn install(
        &mut self,
        bundle: &Path,
        keys: &dyn KeyRing,
        older: bool,
    ) -> BundleResult<Receipt> {
        let bundle = VerifiedBundle::open(bundle, keys)?;
        let publisher = bundle.publisher().to_owned();
        let head = bundle.head().clone();
        let statement = head.statement();
        let digest = head.digest();
        let _lock = self.lock()?;
        if self.path(STALE).exists() {
            self.rebuild(keys)?;
        }
        let home = self.home(statement.kind, &statement.id);
        let current = Self::pointer(&home, CURRENT)?;
        if let (Some(current), false) = (&current, older) {
            let installed = Self::head(&home, current)
                .map(|head| head.statement().version.clone())
                .unwrap_or_default();
            if numbers(&statement.version) < numbers(&installed) {
                return unsuitable(format!(
                    "{} {} is older than the installed {installed}",
                    statement.id, statement.version
                ));
            }
        }
        if let Some(checkpoint) = head.checkpoint() {
            self.witness(|witness| witness.accept(checkpoint))?;
        }
        let staged = self.unfinished()?;
        let result = bundle
            .extract(&staged)
            .and_then(|head| self.settle(&staged, &head, &publisher, current));
        if result.is_err() {
            ignore_missing(std::fs::remove_dir_all(&staged))?;
        }
        result?;
        Ok(Receipt {
            kind: statement.kind,
            id: statement.id.clone(),
            version: statement.version.clone(),
            digest,
            publisher,
            replaced: current.filter(|current| *current != digest),
        })
    }

    /// Moves a complete version into place and makes it current.
    fn settle(
        &mut self,
        staged: &Path,
        head: &Head,
        publisher: &str,
        current: Option<Checksum>,
    ) -> BundleResult {
        let statement = head.statement();
        let digest = head.digest();
        let installed = match statement.kind {
            BundleKind::Pack => Some(self.describe(staged, head, publisher.into())?),
            BundleKind::Skill => None,
        };
        let home = self.home(statement.kind, &statement.id);
        let versions = home.join(VERSIONS);
        private_folder(&versions)?;
        let folder = versions.join(digest.to_string());
        if folder.exists() {
            if verify_folder(&folder, head).is_ok() {
                std::fs::remove_dir_all(staged)?;
            } else {
                std::fs::rename(&folder, self.unfinished()?)?;
                std::fs::rename(staged, &folder)?;
            }
        } else {
            std::fs::rename(staged, &folder)?;
        }
        self.replace(
            &versions.join(format!("{digest}.{HEAD}")),
            &head.to_bytes()?,
        )?;
        let previous = match current {
            Some(current) if current != digest => Some(current),
            _ => Self::pointer(&home, PREVIOUS)?.filter(|previous| *previous != digest),
        };
        self.switch(statement.kind, &statement.id, installed, |store| {
            store.set_pointer(&home, PREVIOUS, previous.as_ref())?;
            store.set_pointer(&home, CURRENT, Some(&digest))
        })?;
        self.sweep(&home, &[Some(digest), previous]);
        Ok(())
    }

    /// Changes pointers and the registry together.
    fn switch(
        &mut self,
        kind: BundleKind,
        id: &str,
        installed: Option<Installed>,
        pointers: impl FnOnce(&Self) -> BundleResult,
    ) -> BundleResult {
        if kind == BundleKind::Skill {
            return pointers(self);
        }
        let mut packs = self.reload()?;
        packs.retain(|pack| pack.manifest.id != id);
        packs.extend(installed);
        let bytes = compile(&packs, &self.place.key)?;
        self.replace(&self.path(STALE), b"")?;
        pointers(self)?;
        self.publish(bytes)
    }

    /// Reads the registry again, because another program may have changed it before the lock.
    fn reload(&mut self) -> BundleResult<Vec<Installed>> {
        if self.path(STALE).exists() {
            return unsuitable("an earlier change was interrupted; refresh the store first");
        }
        self.registry = Registry::open(&self.path(REGISTRY), &self.place.key)?;
        self.registry
            .iter()
            .map(|pack| pack.to_installed())
            .collect()
    }

    fn publish(&mut self, bytes: Vec<u8>) -> BundleResult {
        self.replace(&self.path(REGISTRY), &bytes)?;
        ignore_missing(std::fs::remove_file(self.path(STALE)))?;
        self.registry = Registry::parse(bytes, &self.place.key)?;
        Ok(())
    }

    /// Deletes versions that nothing points to. A file that is in use stays until the next time.
    fn sweep(&self, home: &Path, keep: &[Option<Checksum>]) {
        let Ok(entries) = std::fs::read_dir(home.join(VERSIONS)) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let kept = keep
                .iter()
                .flatten()
                .any(|digest| name.starts_with(&digest.to_string()));
            if !kept {
                let path = entry.path();
                std::fs::remove_dir_all(&path)
                    .or_else(|_| std::fs::remove_file(&path))
                    .unwrap_or_default();
            }
        }
    }

    /// Removes a pack or a skill with all its versions. Data that a pack kept is not part of this.
    pub fn remove(&mut self, kind: BundleKind, id: &str) -> BundleResult {
        let _lock = self.lock()?;
        self.installed_id(kind, id)?;
        let home = self.home(kind, id);
        let gone = self.unfinished()?;
        self.switch(kind, id, None, |_| Ok(std::fs::rename(&home, &gone)?))?;
        std::fs::remove_dir_all(&gone).unwrap_or_default();
        Ok(())
    }

    /// Refuses names that are not installed, and with them every path that is not a name.
    fn installed_id(&self, kind: BundleKind, id: &str) -> BundleResult {
        if self.names(kind)?.iter().any(|name| name == id) {
            Ok(())
        } else {
            unsuitable(format!("`{}` is not installed", id.escape_debug()))
        }
    }

    /// The version before the current one is still here.
    pub fn has_previous(&self, kind: BundleKind, id: &str) -> bool {
        matches!(Self::pointer(&self.home(kind, id), PREVIOUS), Ok(Some(_)))
    }

    /// Goes back to the version before the current one.
    pub fn rollback(
        &mut self,
        kind: BundleKind,
        id: &str,
        keys: &dyn KeyRing,
    ) -> BundleResult<Checksum> {
        let _lock = self.lock()?;
        self.installed_id(kind, id)?;
        let home = self.home(kind, id);
        let current = Self::pointer(&home, CURRENT)?;
        let Some(previous) = Self::pointer(&home, PREVIOUS)? else {
            return unsuitable(format!("there is no earlier version of {id}"));
        };
        let (head, publisher) = self.check_version(kind, id, &previous, keys)?;
        let installed = match kind {
            BundleKind::Pack => {
                let folder = home.join(VERSIONS).join(previous.to_string());
                Some(self.describe(&folder, &head, publisher)?)
            }
            BundleKind::Skill => None,
        };
        self.switch(kind, id, installed, |store| {
            store.set_pointer(&home, CURRENT, Some(&previous))?;
            store.set_pointer(&home, PREVIOUS, current.as_ref())
        })?;
        Ok(previous)
    }

    fn names(&self, kind: BundleKind) -> BundleResult<Vec<String>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(self.path(folder_of(kind)))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().join(CURRENT).is_file() {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Installed skills with the folder of their current version. Each one is checked, so a skill
    /// that somebody changed by hand is reported and not used.
    pub fn skills(&self, keys: &dyn KeyRing) -> BundleResult<Vec<(String, BundleResult<PathBuf>)>> {
        Ok(self
            .names(BundleKind::Skill)?
            .into_iter()
            .map(|id| {
                let checked = self.verify(BundleKind::Skill, &id, keys).map(|digest| {
                    self.home(BundleKind::Skill, &id)
                        .join(VERSIONS)
                        .join(digest.to_string())
                });
                (id, checked)
            })
            .collect())
    }

    /// Checks the current version of a pack or a skill completely.
    pub fn verify(&self, kind: BundleKind, id: &str, keys: &dyn KeyRing) -> BundleResult<Checksum> {
        self.installed_id(kind, id)?;
        let Some(current) = Self::pointer(&self.home(kind, id), CURRENT)? else {
            return unsuitable(format!("{id} is not installed"));
        };
        self.check_version(kind, id, &current, keys)?;
        Ok(current)
    }

    /// Writes the registry again from the packs that are intact and still trusted, and answers
    /// the others with the reason. Needed after a key or a bundle was revoked.
    pub fn refresh(&mut self, keys: &dyn KeyRing) -> BundleResult<Vec<(String, BundleError)>> {
        let _lock = self.lock()?;
        self.rebuild(keys)
    }

    fn trusted_pack(&self, id: &str, keys: &dyn KeyRing) -> BundleResult<Installed> {
        let home = self.home(BundleKind::Pack, id);
        let Some(digest) = Self::pointer(&home, CURRENT)? else {
            return unsuitable(format!("{id} is not installed"));
        };
        let (head, publisher) = self.check_version(BundleKind::Pack, id, &digest, keys)?;
        let folder = home.join(VERSIONS).join(digest.to_string());
        self.describe(&folder, &head, publisher)
    }

    fn rebuild(&mut self, keys: &dyn KeyRing) -> BundleResult<Vec<(String, BundleError)>> {
        ignore_missing(std::fs::remove_dir_all(self.path(STAGING)))?;
        let mut good = Vec::new();
        let mut bad = Vec::new();
        for id in self.names(BundleKind::Pack)? {
            let checked = self.trusted_pack(&id, keys);
            match checked {
                Ok(installed) => good.push(installed),
                Err(error) => bad.push((id, error)),
            }
        }
        let bytes = compile(&good, &self.place.key)?;
        self.publish(bytes)?;
        Ok(bad)
    }

    fn read_witness(&self) -> BundleResult<Witness> {
        match std::fs::read(self.path(WITNESS)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| BundleError::Damaged(format!("{WITNESS}: {error}"))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Witness::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Changes what this device knows about the logs, if the change succeeds.
    fn witness(&self, change: impl FnOnce(&mut Witness) -> BundleResult) -> BundleResult {
        let mut witness = self.read_witness()?;
        change(&mut witness)?;
        let bytes = serde_json::to_vec(&witness)
            .map_err(|error| BundleError::Unsuitable(error.to_string()))?;
        self.replace(&self.path(WITNESS), &bytes)?;
        Ok(())
    }

    /// Number of entries of a log that this device has. The next fetch starts there.
    pub fn log_size(&self, origin: &str) -> BundleResult<u64> {
        Ok(self.read_witness()?.size(origin))
    }

    /// Takes entries that were fetched from a log and compares them with every bundle so far.
    pub fn extend_log(
        &self,
        checkpoint: &Checkpoint,
        entries: &[Checksum],
        keys: &dyn KeyRing,
    ) -> BundleResult {
        checkpoint.verify(keys)?;
        let _lock = self.lock()?;
        self.witness(|witness| witness.extend(checkpoint, entries))
    }
}
