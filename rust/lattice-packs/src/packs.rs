//! Everything the application does with packs.

use std::collections::BTreeMap;
use std::io::{BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};
use std::time::Duration;

use lattice_plugin_api::bundle::{BundleKind, VerifiedBundle};
use lattice_plugin_api::checksum::{BundleError, Checksum};
use lattice_plugin_api::client::{PluginHost, Settings as HostSettings};
use lattice_plugin_api::daemon::Component;
use lattice_plugin_api::manifest::{Approval, Manifest, PackKind};
use lattice_plugin_api::store::{PackStore, Place, Receipt};
use lattice_plugin_api::types::{
    Blob, BlobId, Content, ErrorCode, Outcome, PackError, PackResult, Request, TrustLabel,
};
use lattice_plugin_api::wire::{check_outcome, is_plain_file_name};
use lattice_sandbox::piped::{self, Room};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::approvals::Approvals;
use crate::doors::Doors;
use crate::native::{places_for_memory, Job, NativePacks, WorkerKey};
use crate::records::Records;
use crate::runs::{Finished, Run, Runs, SavedFile};
use crate::screens::{self, Screen};
use crate::secret::InstallSecret;
use crate::services::{Caller, Services};
use crate::session::Session;
use crate::trust::{KnownKey, Trust};
use crate::{lock, now_ms};

/// Ending of a bundle file.
pub const BUNDLE_ENDING: &str = "latticepack";

const MOST_RUNS_PER_CALLER: usize = 8;
/// Whom the runs of the application itself belong to. No person has this name.
const OWN_USER: &str = "\0application";
const MOST_HOSTS: usize = 64;
/// How long a native process waits for the next run.
const NATIVE_IDLE: Duration = Duration::from_secs(30);

/// Where packs live, and what runs them.
#[derive(Debug, Clone)]
pub struct Setup {
    /// Folder of this application for packs. It belongs to [`Packs`] alone.
    pub root: PathBuf,
    /// Folder with the signed bundles that came with the program.
    pub shipped: Option<PathBuf>,
    /// `lattice-pluginhostd`, which runs WASM packs.
    pub plugin_host: Option<PathBuf>,
    /// Memory of this computer in bytes.
    pub memory: u64,
    /// Rust target triple of this computer.
    pub target: String,
}

/// The Rust target triple that this program was built for.
pub fn own_target() -> String {
    let system = match std::env::consts::OS {
        "macos" => "apple-darwin",
        "windows" => "pc-windows-msvc",
        "linux" if cfg!(target_env = "musl") => "unknown-linux-musl",
        "linux" => "unknown-linux-gnu",
        other => other,
    };
    format!("{}-{system}", std::env::consts::ARCH)
}

/// What the owner decided about one pack.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub enabled: bool,
    /// Rights the owner agreed to. A version that asks for others has to be agreed to again.
    pub agreed: Option<String>,
    /// Addresses for a pack that lets the owner name them.
    pub hosts: Vec<String>,
    /// Version the owner went back from. It is offered, but not installed by itself again.
    pub left: Option<String>,
}

/// A pack for a list on the screen.
#[derive(Debug, Clone, Serialize)]
pub struct PackView {
    pub manifest: Manifest,
    pub publisher: String,
    pub digest: String,
    pub installed: bool,
    pub enabled: bool,
    /// The owner agreed to exactly the rights that this version asks for.
    pub agreed: bool,
    pub rights: String,
    pub hosts: Vec<String>,
    /// Newer version that came with the program.
    pub update: Option<String>,
    /// The version before is still here to go back to.
    pub previous: bool,
    /// Screen of its own, served apart from the application.
    pub ui: Option<Screen>,
    /// Approval of each action.
    pub approvals: BTreeMap<String, Approval>,
    /// Why this computer cannot run it.
    pub problem: Option<String>,
}

/// A file for a run.
#[derive(Debug, Clone)]
pub struct InputFile {
    pub slot: String,
    pub name: String,
    pub media_type: String,
    pub path: PathBuf,
    pub label: TrustLabel,
}

/// One call of one action.
#[derive(Debug, Clone)]
pub struct Order {
    pub pack: String,
    pub action: String,
    pub input: Value,
    pub files: Vec<InputFile>,
    pub locale: String,
    pub utc_offset_minutes: i32,
    pub label: TrustLabel,
}

/// The packs of this installation.
pub struct Packs {
    setup: Setup,
    store: RwLock<PackStore>,
    trust: RwLock<Trust>,
    choices: Mutex<BTreeMap<String, Choice>>,
    records: Records,
    wasm: Option<PluginHost>,
    native: NativePacks,
    services: Arc<dyn Services>,
    pub runs: Runs,
    pub approvals: Approvals,
}

fn refused(error: &BundleError) -> PackError {
    let code = match error {
        BundleError::Untrusted(_) | BundleError::Revoked(_) => ErrorCode::Denied,
        BundleError::Unsuitable(_) => ErrorCode::Unsupported,
        BundleError::Damaged(_) => ErrorCode::InvalidInput,
        BundleError::Io(_) => ErrorCode::Unavailable,
    };
    PackError::new(code, error.to_string())
}

fn io(error: impl std::fmt::Display) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

fn missing(id: &str) -> PackError {
    PackError::new(
        ErrorCode::NotFound,
        format!("`{}` is not installed", id.escape_debug()),
    )
}

/// Checksum of all that a manifest asks for, so that a change is noticed.
fn rights(manifest: &Manifest) -> PackResult<Checksum> {
    let approvals: Vec<_> = manifest
        .actions
        .iter()
        .map(|action| (&action.name, &action.effects))
        .collect();
    serde_json::to_vec(&(
        &manifest.id,
        manifest.kind,
        &manifest.capabilities,
        &manifest.effects,
        approvals,
    ))
    .map(|text| Checksum::of(&text))
    .map_err(io)
}

fn numbers(version: &str) -> Vec<u32> {
    version
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Installed {
    manifest: Manifest,
    digest: Checksum,
    folder: PathBuf,
    component: Component,
}

impl Packs {
    /// Opens the packs of an installation. Nothing starts until a pack runs.
    pub fn open(
        setup: Setup,
        secret: &InstallSecret,
        trust: Trust,
        services: Arc<dyn Services>,
    ) -> PackResult<Self> {
        let root = setup.root.clone();
        std::fs::create_dir_all(&root).map_err(io)?;
        let root = root.canonicalize().map_err(io)?;
        let place = Place {
            root: root.join("store"),
            key: secret.derive("registry"),
            target: setup.target.clone(),
        };
        let store = PackStore::open(place, &trust).map_err(|error| refused(&error))?;
        let choices = match std::fs::read(root.join("choices.json")) {
            Ok(text) => serde_json::from_slice(&text)?,
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(io(error)),
        };
        let wasm = setup
            .plugin_host
            .as_ref()
            .filter(|_| piped::is_enforced())
            .map(|program| wasm_host(program, &root, secret, setup.memory))
            .transpose()?;
        let packs = Self {
            store: RwLock::new(store),
            trust: RwLock::new(trust),
            choices: Mutex::new(choices),
            records: Records::open(&root.join("records.sqlite3"), secret.derive("records"))?,
            wasm,
            native: NativePacks::open(
                &root.join("rooms"),
                places_for_memory(setup.memory),
                NATIVE_IDLE,
            )
            .map_err(io)?,
            services,
            runs: Runs::open(&root.join("runs")).map_err(io)?,
            approvals: Approvals::default(),
            setup: Setup { root, ..setup },
        };
        packs.renew();
        Ok(packs)
    }

    /// Brings packs that the owner installed to the version that came with this program. A new
    /// version that asks for other rights stays off until the owner agrees.
    fn renew(&self) {
        let chosen: Vec<String> = lock(&self.choices).keys().cloned().collect();
        let shipped = self.shipped();
        for (id, path) in chosen.iter().filter_map(|id| Some((id, shipped.get(id)?))) {
            let old = match self.installed(id) {
                Err(_) => true,
                Ok(known) => self.inspect(path).is_ok_and(|(manifest, _, digest)| {
                    let left = lock(&self.choices)
                        .get(id)
                        .and_then(|choice| choice.left.clone());
                    numbers(&manifest.version) >= numbers(&known.manifest.version)
                        && digest != known.digest
                        && left != Some(manifest.version)
                }),
            };
            if old {
                if let Err(error) = self.install(path, false) {
                    tracing::warn!("{id} stays as it is: {error}");
                }
            }
        }
    }

    /// Process of the plugin host, while there is one.
    pub fn plugin_host_process(&self) -> Option<u32> {
        self.wasm.as_ref().and_then(PluginHost::process_id)
    }

    pub fn native(&self) -> &NativePacks {
        &self.native
    }

    fn problem(&self, manifest: &Manifest) -> Option<String> {
        if !piped::is_enforced() {
            return Some("this computer has no sandbox for packs".into());
        }
        (manifest.kind == PackKind::Wasm && self.wasm.is_none())
            .then(|| "the plugin host is not installed".into())
    }

    fn view(
        &self,
        manifest: Manifest,
        publisher: &str,
        digest: Checksum,
        installed: bool,
    ) -> PackResult<PackView> {
        let choice = lock(&self.choices)
            .get(&manifest.id)
            .cloned()
            .unwrap_or_default();
        let rights = rights(&manifest)?.to_string();
        Ok(PackView {
            publisher: publisher.into(),
            digest: digest.to_string(),
            installed,
            enabled: installed && choice.enabled,
            agreed: installed && choice.agreed.as_deref() == Some(rights.as_str()),
            rights,
            hosts: choice.hosts,
            update: None,
            previous: false,
            ui: None,
            approvals: manifest
                .actions
                .iter()
                .map(|action| (action.name.clone(), manifest.approval(action)))
                .collect(),
            problem: self.problem(&manifest),
            manifest,
        })
    }

    /// Signed bundles that came with the program, by id. Unreadable ones are left out and noted.
    fn shipped(&self) -> BTreeMap<String, PathBuf> {
        let Some(entries) = self
            .setup
            .shipped
            .as_ref()
            .and_then(|folder| std::fs::read_dir(folder).ok())
        else {
            return BTreeMap::new();
        };
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|end| end == BUNDLE_ENDING))
            .filter_map(|path| {
                let id = path.file_stem()?.to_str()?.to_owned();
                Some((id, path))
            })
            .collect()
    }

    fn inspect(&self, bundle: &Path) -> PackResult<(Manifest, String, Checksum)> {
        let mut bundle = VerifiedBundle::<BufReader<_>>::open(bundle, &*read(&self.trust))
            .map_err(|error| refused(&error))?;
        let manifest = bundle.manifest().map_err(|error| refused(&error))?;
        let digest = bundle.head().digest();
        Ok((manifest, bundle.publisher().to_owned(), digest))
    }

    /// Checks a bundle and shows what it asks for, without installing it.
    pub fn preview(&self, bundle: &Path) -> PackResult<PackView> {
        let (manifest, publisher, digest) = self.inspect(bundle)?;
        self.view(manifest, &publisher, digest, false)
    }

    /// Installed packs, and those that came with the program.
    pub fn list(&self) -> PackResult<Vec<PackView>> {
        let mut views = BTreeMap::new();
        let store = read(&self.store);
        for pack in store.registry().iter() {
            let manifest = pack.manifest().map_err(|error| refused(&error))?;
            let mut view = self.view(manifest, pack.publisher(), pack.digest(), true)?;
            view.previous = store.has_previous(BundleKind::Pack, &view.manifest.id);
            match screens::find(&view.manifest.id, &store.folder(&pack)) {
                Ok(screen) => view.ui = screen,
                Err(error) => view.problem = view.problem.or(Some(error.to_string())),
            }
            views.insert(view.manifest.id.clone(), view);
        }
        drop(store);
        for (id, path) in self.shipped() {
            match self.inspect(&path) {
                Ok((manifest, publisher, digest)) => match views.get_mut(&id) {
                    Some(known) => {
                        let newer = numbers(&manifest.version) > numbers(&known.manifest.version);
                        known.update = newer.then_some(manifest.version);
                    }
                    None => {
                        let view = self.view(manifest, &publisher, digest, false)?;
                        views.insert(id, view);
                    }
                },
                Err(error) => tracing::warn!("{} is not offered: {error}", path.display()),
            }
        }
        Ok(views.into_values().collect())
    }

    pub fn is_installed(&self, id: &str) -> bool {
        read(&self.store).registry().get(id).is_some()
    }

    fn installed(&self, id: &str) -> PackResult<Installed> {
        let store = read(&self.store);
        let pack = store.registry().get(id).ok_or_else(|| missing(id))?;
        Ok(Installed {
            manifest: pack.manifest().map_err(|error| refused(&error))?,
            digest: pack.digest(),
            folder: store.folder(&pack),
            component: store.component(&pack),
        })
    }

    /// Installs or updates a pack that came with the program.
    pub fn install_shipped(&self, id: &str) -> PackResult<Receipt> {
        let bundle = self.shipped().remove(id).ok_or_else(|| {
            PackError::new(ErrorCode::NotFound, "no such pack came with the program")
        })?;
        self.install(&bundle, false)
    }

    /// Installs a signed bundle. The pack stays off until the owner agrees to its rights.
    pub fn install(&self, bundle: &Path, older: bool) -> PackResult<Receipt> {
        let receipt = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .install(bundle, &*read(&self.trust), older)
            .map_err(|error| refused(&error))?;
        self.changed(&receipt.id);
        if receipt.kind == BundleKind::Pack {
            self.choose(|choices| choices.entry(receipt.id.clone()).or_default().left = None)?;
            self.warm(&receipt.id);
        }
        Ok(receipt)
    }

    /// Compiles a WASM pack now, so that its first run starts fast.
    fn warm(&self, id: &str) {
        let Ok(pack) = self.installed(id) else { return };
        let Some(host) = self
            .wasm
            .as_ref()
            .filter(|_| pack.manifest.kind == PackKind::Wasm)
        else {
            return;
        };
        if let Err(error) = host.prepare(&pack.component) {
            tracing::warn!("{id} is compiled at its first run: {error}");
        }
    }

    /// Ends what still runs with the old version or the old rights.
    fn changed(&self, id: &str) {
        self.runs.cancel_pack(id);
        self.native.stop_idle(Some(id));
    }

    /// Removes a pack, and its records when the owner wants that.
    pub fn remove(&self, id: &str, records: bool) -> PackResult<()> {
        self.changed(id);
        self.store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(BundleKind::Pack, id)
            .map_err(|error| refused(&error))?;
        self.choose(|choices| choices.remove(id))?;
        if records {
            self.records.erase(id, None)?;
        }
        Ok(())
    }

    /// Goes back to the version before.
    pub fn rollback(&self, id: &str) -> PackResult<()> {
        let left = self.installed(id)?.manifest.version;
        self.changed(id);
        self.store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .rollback(BundleKind::Pack, id, &*read(&self.trust))
            .map_err(|error| refused(&error))?;
        self.choose(|choices| choices.entry(id.into()).or_default().left = Some(left))
    }

    fn choose<T>(&self, change: impl FnOnce(&mut BTreeMap<String, Choice>) -> T) -> PackResult<T> {
        let mut choices = lock(&self.choices);
        let mut changed = choices.clone();
        let answer = change(&mut changed);
        let text = serde_json::to_vec_pretty(&changed).map_err(io)?;
        crate::write_private(&self.setup.root.join("choices.json"), &text).map_err(io)?;
        *choices = changed;
        Ok(answer)
    }

    /// Switches a pack on. `agreed` names the rights that the owner saw.
    pub fn enable(&self, id: &str, agreed: &str) -> PackResult<()> {
        let pack = self.installed(id)?;
        if rights(&pack.manifest)?.to_string() != agreed {
            return Err(PackError::new(
                ErrorCode::Conflict,
                "the pack asks for other rights now; look at them again",
            ));
        }
        self.changed(id);
        self.choose(|choices| {
            let choice = choices.entry(id.into()).or_default();
            choice.enabled = true;
            choice.agreed = Some(agreed.into());
        })
    }

    pub fn disable(&self, id: &str) -> PackResult<()> {
        self.installed(id)?;
        self.choose(|choices| choices.entry(id.into()).or_default().enabled = false)?;
        self.changed(id);
        Ok(())
    }

    /// Names the addresses that a pack with `user_hosts` or streams may reach.
    pub fn set_hosts(&self, id: &str, hosts: &[String]) -> PackResult<()> {
        self.installed(id)?;
        let hosts: Vec<String> = hosts
            .iter()
            .map(|host| host.trim().trim_end_matches('.').to_ascii_lowercase())
            .collect();
        let valid = |host: &String| {
            !host.is_empty()
                && host.len() <= 253
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        };
        if hosts.len() > MOST_HOSTS || !hosts.iter().all(valid) {
            return Err(PackError::invalid(
                "give up to 64 host names without a scheme or a path",
            ));
        }
        self.changed(id);
        self.choose(|choices| choices.entry(id.into()).or_default().hosts = hosts)
    }

    pub fn trusted_keys(&self) -> Vec<KnownKey> {
        read(&self.trust).keys().to_vec()
    }

    pub fn trust_key(&self, public_key: &str, publisher: &str) -> PackResult<()> {
        self.trust
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .add(public_key, publisher)
            .map_err(|error| PackError::invalid(error.to_string()))
    }

    /// Takes trust away and stops the packs of this key. Answers which packs those are.
    pub fn revoke_key(&self, public_key: &str) -> PackResult<Vec<String>> {
        let known = self
            .trust
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .revoke(public_key)
            .map_err(io)?;
        if !known {
            return Err(PackError::new(ErrorCode::NotFound, "no such key"));
        }
        let stopped = self
            .store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refresh(&*read(&self.trust))
            .map_err(|error| refused(&error))?;
        let ids: Vec<String> = stopped.into_iter().map(|(id, _)| id).collect();
        for id in &ids {
            self.changed(id);
        }
        Ok(ids)
    }

    /// Bytes that a pack keeps in a workspace.
    pub fn records_size(&self, workspace: &str, id: &str) -> PackResult<u64> {
        self.records.size(workspace, id)
    }

    /// Checks an order and starts it on a thread of its own.
    pub fn start(self: &Arc<Self>, caller: &Caller, mut order: Order) -> PackResult<Arc<Run>> {
        let (pack, choice) = self.ready(&order)?;
        let mine = self.runs.list(caller);
        if mine.iter().filter(|run| run.is_running()).count() >= MOST_RUNS_PER_CALLER {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "too many packs run at once",
            ));
        }
        let run = self.runs.start(&order.pack, &order.action, caller)?;
        for (index, file) in order.files.iter_mut().enumerate() {
            if let Err(error) = hold(file, &run.folder.join(format!("input-{index}"))) {
                run.finish(Err(io(&error)));
                return Err(io(error));
            }
        }
        let (packs, own) = (Arc::clone(self), Arc::clone(&run));
        let started = std::thread::Builder::new()
            .name("pack-run".into())
            .spawn(move || {
                let result = packs.perform(&own, &pack, &choice, &order);
                own.finish(result);
            });
        if let Err(error) = started {
            run.finish(Err(io(&error)));
            return Err(io(error));
        }
        Ok(run)
    }

    /// Runs an order of the application itself to its end and keeps nothing of it.
    ///
    /// It blocks, and the time limit of the pack ends it.
    pub fn ask(self: &Arc<Self>, order: &Order) -> PackResult<Value> {
        let caller = Caller {
            user: OWN_USER.into(),
            workspace: String::new(),
        };
        let (pack, choice) = self.ready(order)?;
        let run = self.runs.start(&order.pack, &order.action, &caller)?;
        let result = self.perform(&run, &pack, &choice, order);
        self.runs.remove(&run);
        result.map(|finished| finished.output)
    }

    /// What the owner chose for a pack that is on, with exactly the rights they agreed to.
    fn agreed(&self, manifest: &Manifest) -> PackResult<Choice> {
        let choice = lock(&self.choices)
            .get(&manifest.id)
            .cloned()
            .unwrap_or_default();
        if !choice.enabled || choice.agreed != Some(rights(manifest)?.to_string()) {
            return Err(PackError::denied(format!(
                "switch `{}` on first and agree to what it asks for",
                manifest.id
            )));
        }
        Ok(choice)
    }

    /// One file of the screen of a pack that is on, with its media type.
    pub fn screen_file(&self, id: &str, path: &str) -> PackResult<(&'static str, Vec<u8>)> {
        let pack = self.installed(id)?;
        self.agreed(&pack.manifest)?;
        screens::read(&pack.folder, path)
    }

    /// Folder of the page for other devices, of a pack that is on and declares one.
    pub fn nearby_page(&self, id: &str) -> PackResult<String> {
        let pack = self.installed(id)?;
        self.agreed(&pack.manifest)?;
        let nearby = pack.manifest.capabilities.nearby;
        nearby
            .map(|nearby| nearby.page)
            .ok_or_else(|| PackError::denied(format!("`{id}` has no page for other devices")))
    }

    /// Checks everything that can be known before a run.
    fn ready(&self, order: &Order) -> PackResult<(Installed, Choice)> {
        let pack = self.installed(&order.pack)?;
        let choice = self.agreed(&pack.manifest)?;
        if let Some(problem) = self.problem(&pack.manifest) {
            return Err(PackError::new(ErrorCode::Unavailable, problem));
        }
        let files = order
            .files
            .iter()
            .map(|file| (file.slot.as_str(), file.media_type.as_str()));
        pack.manifest
            .check_call(&order.action, &order.input, files)
            .map_err(|error| PackError::invalid(error.message).at(error.path))?;
        Ok((pack, choice))
    }

    fn perform(
        &self,
        run: &Arc<Run>,
        pack: &Installed,
        choice: &Choice,
        order: &Order,
    ) -> PackResult<Finished> {
        let manifest = &pack.manifest;
        let action = manifest
            .action(&order.action)
            .ok_or_else(|| PackError::invalid("no such action"))?;
        let mut blobs = Vec::new();
        let mut label = order.label.clone();
        for (index, file) in order.files.iter().enumerate() {
            let (size, sha256) = measure(&file.path)?;
            label = label.join(&file.label);
            blobs.push(Blob {
                id: BlobId(u32::try_from(index).unwrap_or(u32::MAX)),
                slot: file.slot.clone(),
                name: file.name.clone(),
                media_type: file.media_type.clone(),
                size,
                sha256,
                label: file.label.clone(),
                path: None,
            });
        }
        let mut seed = [0; 8];
        getrandom::fill(&mut seed).map_err(io)?;
        let request = Request {
            action: order.action.clone(),
            input: order.input.clone(),
            locale: order.locale.clone(),
            now_ms: now_ms(),
            utc_offset_minutes: order.utc_offset_minutes,
            seed: u64::from_le_bytes(seed),
            label: label.clone(),
            blobs,
        };
        let inputs: Vec<PathBuf> = order.files.iter().map(|file| file.path.clone()).collect();
        let session = Session {
            manifest,
            action,
            run,
            services: self.services.as_ref(),
            records: &self.records,
            approvals: &self.approvals,
            hosts: &choice.hosts,
            blobs: Mutex::new(inputs.clone()),
            private: AtomicBool::new(!order.files.is_empty()),
            label: Mutex::new(label),
            streams: Mutex::default(),
        };
        let result = match (manifest.kind, &self.wasm) {
            (PackKind::Wasm, Some(host)) => host
                .invoke(manifest, &pack.component, &request, &session)
                .and_then(|outcome| save(outcome, None, &run.folder)),
            (PackKind::Wasm, None) => Err(io("the plugin host is not installed")),
            (PackKind::Native, _) => {
                let job = Job {
                    key: WorkerKey {
                        pack: manifest.id.clone(),
                        digest: pack.digest,
                        rights: rights(manifest)?,
                        policy_epoch: lattice_base::runtime::epoch::policy(),
                        caller: run.caller.clone(),
                        doors: Doors::of(manifest, &order.input),
                    },
                    manifest,
                    program: &pack.component.path,
                    bundle: &pack.folder,
                    request,
                    inputs: &inputs,
                    host: &session,
                };
                self.native.run(&job, |outcome, work| {
                    check_outcome(manifest, action, &outcome, |path| {
                        produced(work, path).map(|(_, size)| size)
                    })?;
                    save(outcome, Some(work), &run.folder)
                })
            }
        };
        session.close();
        let mut finished = result?;
        finished.label = lock(&session.label).clone();
        if !finished.proposals.is_empty() || !finished.effects.is_empty() {
            self.services
                .propose(&run.caller, &manifest.id, &finished)?;
        }
        Ok(finished)
    }
}

/// The plugin host in a room where it sees only installed packs and its cache.
fn wasm_host(
    program: &Path,
    root: &Path,
    secret: &InstallSecret,
    memory: u64,
) -> PackResult<PluginHost> {
    let (cache, store) = (root.join("compiled"), root.join("store"));
    std::fs::create_dir_all(&cache).map_err(io)?;
    let settings = HostSettings::new(
        program.to_path_buf(),
        cache.clone(),
        secret.derive("compiled"),
        memory,
    );
    let room = Room {
        program: program.to_path_buf(),
        cwd: cache.clone(),
        read: vec![store],
        write: vec![cache],
        file_size: 1024 * 1024 * 1024,
        ..Room::default()
    };
    Ok(PluginHost::new(settings).confined(Box::new(move |command| {
        *command = piped::command(&room).map_err(std::io::Error::other)?;
        Ok(())
    })))
}

fn measure(path: &Path) -> PackResult<(u64, String)> {
    use sha2::Digest;
    let mut file = std::fs::File::open(path).map_err(io)?;
    let mut sum = HashWriter(sha2::Sha256::new());
    let size = std::io::copy(&mut file, &mut sum).map_err(io)?;
    let digest: [u8; 32] = sum.0.finalize().into();
    Ok((size, Checksum(digest).to_string()))
}

struct HashWriter(sha2::Sha256);

impl std::io::Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        sha2::Digest::update(&mut self.0, bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Keeps a file for as long as the run, whatever happens to the original.
fn hold(file: &mut InputFile, own: &Path) -> std::io::Result<()> {
    if std::fs::hard_link(&file.path, own).is_err() {
        std::fs::copy(&file.path, own)?;
    }
    file.path = own.to_path_buf();
    Ok(())
}

/// A file that a native pack wrote: a real file inside its work folder, never a link out of it.
fn produced(work: &Path, path: &str) -> PackResult<(PathBuf, u64)> {
    let outside = || PackError::denied("a result file lies outside of the work folder");
    let work = work.canonicalize().map_err(io)?;
    let real = work.join(path).canonicalize().map_err(|_| {
        PackError::internal(format!(
            "the result file `{}` is missing",
            path.escape_debug()
        ))
    })?;
    if !real.starts_with(&work) {
        return Err(outside());
    }
    let about = std::fs::symlink_metadata(&real).map_err(io)?;
    if !about.is_file() {
        return Err(outside());
    }
    Ok((real, about.len()))
}

/// Keeps the files of a result in the folder of the run.
fn save(outcome: Outcome, work: Option<&Path>, folder: &Path) -> PackResult<Finished> {
    let folder = folder.join("files");
    std::fs::create_dir_all(&folder).map_err(io)?;
    let mut files: Vec<SavedFile> = Vec::new();
    for file in outcome.files {
        if !is_plain_file_name(&file.name) || files.iter().any(|known| known.name == file.name) {
            return Err(PackError::internal(format!(
                "`{}` is not a good name for a result",
                file.name.escape_debug()
            )));
        }
        let path = folder.join(files.len().to_string());
        match (&file.content, work) {
            (Content::Inline(bytes), _) => std::fs::write(&path, &bytes.0).map_err(io)?,
            (Content::File(name), Some(work)) => {
                let (from, _) = produced(work, name)?;
                std::fs::copy(from, &path).map_err(io)?;
            }
            (Content::File(_), None) => return Err(PackError::internal("no work folder")),
        }
        let (size, sha256) = measure(&path)?;
        files.push(SavedFile {
            name: file.name,
            media_type: file.media_type,
            size,
            sha256,
            path,
        });
    }
    Ok(Finished {
        output: outcome.output,
        files,
        proposals: outcome.proposals,
        effects: outcome.effects,
        evidence: outcome.evidence,
        label: TrustLabel::user_direct(),
    })
}
