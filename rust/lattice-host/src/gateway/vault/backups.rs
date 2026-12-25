//! Backups of the protected data folder, and bringing one back at the next start.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{Path as RoutePath, State};
use axum::http::StatusCode;
use axum::Json;
use lattice_auth::audit_sqlite::while_closed;
use lattice_base::pytime::{now_iso, unix_secs_now};
use lattice_base::resource::tasks::{spawn, TaskRegistry};
use lattice_base::resource::{grid_wait, EcoScheduler, WorkClass};
use lattice_sync::capsule::{
    self, Capsule, CapsuleError, Checked, Kind, Progress, Retention, Summary, Taken,
};
use lattice_vault::{Intent, Vault, VaultError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{blocking, note, opened, record, start, Admin, Answer, Api, Failure, VaultState};

/// Where backups go unless a person chose another place.
const FOLDER: &str = "capsules";
const SETTINGS: &str = "backups.json";
const LONGEST_NOTE: usize = 200;

const CHECK: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(3_600);
/// A little less than a day, so that a computer that is on at the same hour gets one every day.
const DAILY: i64 = 22 * 3_600;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// Nothing means [`FOLDER`] in the data folder.
    folder: Option<PathBuf>,
    daily: bool,
    last_daily: i64,
    restored: Option<Restored>,
    /// Why a restore could not be carried out at the last start.
    problem: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Restored {
    snapshot: String,
    taken_at: String,
    at: String,
    safety: Option<String>,
}

fn settings_path(root: &Path) -> PathBuf {
    root.join(lattice_vault::KEY_FOLDER).join(SETTINGS)
}

fn settings(root: &Path) -> Settings {
    std::fs::read(settings_path(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn change_settings(root: &Path, change: impl FnOnce(&mut Settings)) -> Result<(), CapsuleError> {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut settings = settings(root);
    change(&mut settings);
    let bytes =
        serde_json::to_vec(&settings).map_err(|error| CapsuleError::Io(error.to_string()))?;
    lattice_vault::sealed::replace(&settings_path(root), &bytes)?;
    Ok(())
}

fn own_folder(root: &Path, vault: &Vault) -> Result<PathBuf, CapsuleError> {
    let key = vault.scope_key(capsule::SCOPE)?;
    Ok(root.join(FOLDER).join(key.id().to_string()))
}

/// The folder that this data folder's backups go to. A chosen folder must have its mark, or the
/// drive that belongs there is not connected.
fn chosen_folder(root: &Path, vault: &Vault) -> Result<PathBuf, CapsuleError> {
    let Some(folder) = settings(root).folder else {
        return own_folder(root, vault);
    };
    if capsule::exists(&folder)? {
        Ok(folder)
    } else {
        Err(CapsuleError::Refused(format!(
            "{} has no backups; is its drive connected?",
            folder.display()
        )))
    }
}

fn open(root: &Path, vault: &Vault) -> Result<Capsule, CapsuleError> {
    Capsule::open(&chosen_folder(root, vault)?, vault, &now_iso())
}

/// Puts the changed key file beside the backups too, so that an old recovery code no longer opens
/// them. A drive that is not connected gets it with its next backup.
pub fn keys_changed(root: &Path) {
    let Some(vault) = start::opened(root) else {
        return;
    };
    let copied = chosen_folder(root, &vault).and_then(|folder| capsule::copy_keys(&folder, &vault));
    if let Err(error) = copied {
        tracing::warn!("the backups keep the old key file until the next backup: {error}");
    }
}

/// The backups that are there now, without opening them.
pub(super) fn snapshot_ids(root: &Path, vault: &Vault) -> Result<Vec<String>, CapsuleError> {
    capsule::snapshot_ids(&chosen_folder(root, vault)?)
}

/// Carries out a restore that waits, before any store opens, and says whether files were replaced.
pub(super) fn finish_restore(vault: &Vault) -> bool {
    let root = vault.root();
    let placed = chosen_folder(root, vault)
        .or_else(|_| own_folder(root, vault))
        .and_then(|folder| {
            let now = now_iso();
            while_closed(root, || {
                capsule::place(root, &folder, (&now, unix_secs_now()))
            })
        });
    let replaced = placed.as_ref().is_ok_and(Option::is_some);
    let noted = match placed {
        Ok(None) => return false,
        Ok(Some(placed)) => {
            tracing::info!("the backup of {} is back in place", placed.taken_at);
            let fields = [
                ("action", "restore a backup"),
                ("snapshot", &placed.snapshot),
            ];
            if record(root, "vault_restored", &fields).is_err() {
                tracing::error!("the restore was not noted in the audit log");
            }
            change_settings(root, |settings| {
                settings.problem = None;
                settings.restored = Some(Restored {
                    snapshot: placed.snapshot,
                    taken_at: placed.taken_at,
                    at: now_iso(),
                    safety: placed.safety,
                });
            })
        }
        Err(error) => {
            tracing::error!("the backup was not brought back: {error}");
            change_settings(root, |settings| settings.problem = Some(error.to_string()))
        }
    };
    if let Err(error) = noted {
        tracing::warn!("the outcome of the restore was not kept: {error}");
    }
    replaced
}

/// Whether the next start brings a backup back.
pub(super) fn restore_waits(root: &Path) -> bool {
    capsule::waiting(root).is_ok_and(|waiting| waiting.is_some())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Work {
    Backup,
    Restore,
    Check,
}

#[derive(Clone, Default)]
struct Seen {
    running: Option<(Option<Work>, Progress)>,
    last: Option<Value>,
    snapshots: Vec<Summary>,
    stored_bytes: u64,
    pieces: usize,
}

/// The backups of one running program. One piece of work runs at a time.
#[derive(Default)]
pub struct Backups {
    seen: Mutex<Seen>,
    /// Held while this program has the backup folder open.
    folder: Mutex<()>,
    halted: AtomicBool,
}

/// The right to work with the backups.
pub(super) struct Claim(Arc<Backups>);

impl Drop for Claim {
    fn drop(&mut self) {
        self.0.seen().running = None;
    }
}

impl Claim {
    /// Waits for a page that is looking into the folder, which is short.
    pub(super) fn folder(&self) -> MutexGuard<'_, ()> {
        self.0.folder.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs one piece of work and keeps how it went. `goes_on` is asked about once a second.
    fn run<T>(
        &self,
        work: Work,
        goes_on: impl Fn() -> bool,
        act: impl FnOnce(capsule::Watch<'_>) -> Result<T, CapsuleError>,
        tell: impl FnOnce(&T) -> Value,
    ) -> Result<T, CapsuleError> {
        self.0.seen().running = Some((Some(work), Progress::default()));
        let mut asked = Instant::now();
        let outcome = act(&mut |progress| {
            self.0.seen().running = Some((Some(work), progress));
            if asked.elapsed() >= Duration::from_secs(1) {
                asked = Instant::now();
                if !goes_on() {
                    return false;
                }
            }
            !self.0.halted.load(Ordering::Acquire)
        });
        let mut last = json!({
            "work": work, "at": now_iso(), "problem": null, "checked": null, "new_bytes": null,
        });
        match &outcome {
            Ok(done) => {
                if let (Value::Object(last), Value::Object(told)) = (&mut last, tell(done)) {
                    last.extend(told);
                }
            }
            Err(error) => last["problem"] = json!(error.to_string()),
        }
        self.0.seen().last = Some(last);
        outcome
    }

    /// Deletes every backup, those with older keys too, and says which place was out of reach.
    pub(super) fn erase_all(&self, root: &Path) -> Result<Vec<String>, CapsuleError> {
        let own = root.join(FOLDER);
        let entries = match std::fs::read_dir(&own) {
            Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        for folder in entries {
            capsule::erase(&folder)?;
        }
        let Some(chosen) = settings(root).folder else {
            return Ok(Vec::new());
        };
        if capsule::exists(&chosen)? {
            capsule::erase(&chosen)?;
            return Ok(Vec::new());
        }
        Ok(vec![chosen.display().to_string()])
    }

    /// Goes on with an empty backup folder after the key of the backups was destroyed. A chosen
    /// folder that is out of reach holds backups that nothing here opens, so it is let go.
    pub(super) fn start_over(&self, root: &Path, vault: &Vault) -> Result<(), CapsuleError> {
        if let Some(chosen) = settings(root).folder {
            if !chosen.is_dir() || Capsule::open(&chosen, vault, &now_iso()).is_err() {
                change_settings(root, |settings| settings.folder = None)?;
            }
        }
        *self.0.seen() = Seen {
            running: Some((None, Progress::default())),
            ..Seen::default()
        };
        Ok(())
    }

    fn take(
        &self,
        root: &Path,
        kind: Kind,
        note: &str,
        goes_on: impl Fn() -> bool,
    ) -> Result<(), CapsuleError> {
        let _folder = self.folder();
        let vault = start::opened(root)
            .ok_or_else(|| CapsuleError::Refused("this data folder is not protected".into()))?;
        let work = |watch: capsule::Watch<'_>| {
            let mut capsule = open(root, &vault)?;
            let at = now_iso();
            let taken = Taken {
                kind,
                note,
                at: &at,
                unix: unix_secs_now(),
            };
            let summary = capsule.take(root, &taken, watch)?;
            capsule.thin(Retention::default())?;
            self.0.look(&capsule)?;
            Ok(summary)
        };
        self.run(
            Work::Backup,
            goes_on,
            work,
            |summary| json!({"new_bytes": summary.new_bytes}),
        )
        .map(drop)
    }
}

impl Backups {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nobody else may work with the backups until the claim is dropped.
    pub(super) fn claim(self: &Arc<Self>) -> Result<Claim, CapsuleError> {
        let mut seen = self.seen();
        if seen.running.is_some() {
            return Err(CapsuleError::Busy);
        }
        seen.running = Some((None, Progress::default()));
        Ok(Claim(Arc::clone(self)))
    }

    /// Ends the work that is running. What it stored is used by the next backup.
    pub fn halt(&self) {
        self.halted.store(true, Ordering::Release);
    }

    fn look(&self, capsule: &Capsule) -> Result<(), CapsuleError> {
        let snapshots = capsule.snapshots()?;
        let stored_bytes = capsule.stored_bytes()?;
        let mut seen = self.seen();
        seen.snapshots = snapshots;
        seen.stored_bytes = stored_bytes;
        seen.pieces = capsule.piece_count();
        Ok(())
    }

    /// Takes the daily backup while nobody needs the computer.
    pub(in crate::gateway) async fn daily(self: Arc<Self>, root: PathBuf) {
        let mut tried: Option<Instant> = None;
        loop {
            grid_wait(CHECK).await;
            let settings = settings(&root);
            let due = settings.daily
                && unix_secs_now() - settings.last_daily >= DAILY
                && tried.is_none_or(|tried| tried.elapsed() >= RETRY)
                && start::opened(&root).is_some_and(|vault| vault.intent() == Intent::Protect);
            if !due || !quiet() {
                continue;
            }
            let own = Arc::clone(&self);
            let folder = root.clone();
            let taken = tokio::task::spawn_blocking(move || {
                own.claim()?.take(&folder, Kind::Daily, "", quiet)?;
                change_settings(&folder, |settings| settings.last_daily = unix_secs_now())
            });
            match taken.await {
                Ok(Ok(())) => {}
                // WHY: somebody came back; what is stored so far makes the next try shorter.
                Ok(Err(CapsuleError::Stopped)) => continue,
                Ok(Err(error)) => tracing::warn!("the daily backup was not taken: {error}"),
                Err(error) => tracing::warn!("the daily backup ended: {error}"),
            }
            tried = Some(Instant::now());
        }
    }
}

fn quiet() -> bool {
    EcoScheduler::process().maintenance_ok(TaskRegistry::process().quiet_for())
}

impl From<CapsuleError> for Failure {
    fn from(error: CapsuleError) -> Self {
        let status = match &error {
            CapsuleError::Vault(VaultError::Invalid(_) | VaultError::WrongKey) => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            CapsuleError::Refused(_) | CapsuleError::Busy | CapsuleError::Damaged(_) => {
                StatusCode::CONFLICT
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self(status, error.to_string())
    }
}

fn shown(summary: &Summary) -> Value {
    json!({
        "id": summary.id, "kind": summary.kind, "taken_at": summary.taken_at,
        "note": summary.note, "databases": summary.databases, "files": summary.files,
        "bytes": summary.bytes, "new_bytes": summary.new_bytes,
    })
}

fn counted(checked: &Checked) -> Value {
    json!({"checked": {
        "whole": checked.is_whole(), "snapshots": checked.snapshots, "pieces": checked.pieces,
        "damaged_pieces": checked.damaged_pieces, "damaged_snapshots": checked.damaged_snapshots,
    }})
}

fn describe(root: &Path, backups: &Backups) -> Result<Value, Failure> {
    let settings = settings(root);
    let mut problem = settings.problem.clone();
    let mut folder = None;
    if let Some(vault) = start::opened(root) {
        match chosen_folder(root, &vault) {
            Ok(place) => {
                if let (true, Ok(_folder)) = (capsule::exists(&place)?, backups.folder.try_lock()) {
                    let looked = Capsule::open(&place, &vault, &now_iso())
                        .and_then(|capsule| backups.look(&capsule));
                    problem = problem.or(looked.err().map(|error| error.to_string()));
                }
                folder = Some(place);
            }
            Err(error) => {
                problem = problem.or_else(|| Some(error.to_string()));
                folder.clone_from(&settings.folder);
            }
        }
    }
    let seen = backups.seen().clone();
    let waiting = capsule::waiting(root)?;
    Ok(json!({
        "available": start::opened(root).is_some(),
        "folder": folder,
        "own_folder": settings.folder.is_none(),
        "daily": settings.daily,
        "snapshots": seen.snapshots.iter().rev().map(shown).collect::<Vec<_>>(),
        "stored_bytes": seen.stored_bytes,
        "pieces": seen.pieces,
        "running": seen.running.map(|(work, progress)| {
            json!({"work": work, "done": progress.done, "total": progress.total})
        }),
        "last": seen.last,
        "waiting": waiting.map(|waiting| {
            json!({"snapshot": waiting.snapshot, "taken_at": waiting.taken_at,
                   "bytes": waiting.bytes})
        }),
        "restored": settings.restored,
        "problem": problem,
    }))
}

pub(super) async fn overview(State(state): State<VaultState>, _: Admin) -> Api {
    let backups = Arc::clone(&state.backups);
    blocking(state, move |root| describe(root, &backups).map(Answer)).await
}

fn a_place(root: &Path, folder: &str) -> Result<PathBuf, Failure> {
    let refuse = |why: &str| Failure(StatusCode::UNPROCESSABLE_ENTITY, why.into());
    let folder = PathBuf::from(folder.trim());
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(refuse("choose a folder that exists, with its whole path"));
    }
    let real = |path: &Path| {
        path.canonicalize()
            .map_err(|error| refuse(&error.to_string()))
    };
    if real(&folder)?.starts_with(real(root)?) {
        return Err(refuse("choose a folder outside of the data folder"));
    }
    Ok(folder)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Wanted {
    /// Empty for the folder inside the data folder.
    folder: Option<String>,
    daily: Option<bool>,
}

pub(super) async fn set(
    State(state): State<VaultState>,
    admin: Admin,
    Json(wanted): Json<Wanted>,
) -> Api {
    let backups = Arc::clone(&state.backups);
    blocking(state, move |root| {
        let vault = opened(root)?;
        note(root, &admin, "change where and when backups are kept")?;
        if let Some(folder) = &wanted.folder {
            let claim = backups.claim()?;
            let _folder = claim.folder();
            let folder = if folder.trim().is_empty() {
                None
            } else {
                let folder = a_place(root, folder)?;
                drop(Capsule::open(&folder, &vault, &now_iso())?);
                Some(folder)
            };
            change_settings(root, |settings| settings.folder = folder)?;
            let mut seen = backups.seen();
            seen.snapshots.clear();
            (seen.stored_bytes, seen.pieces) = (0, 0);
        }
        if let Some(daily) = wanted.daily {
            change_settings(root, |settings| settings.daily = daily)?;
        }
        describe(root, &backups).map(Answer)
    })
    .await
}

/// Starts work that goes on after the answer, and answers with what is running.
async fn begin(
    state: VaultState,
    claim: Claim,
    work: impl FnOnce(&Path, &Claim) -> Result<(), CapsuleError> + Send + 'static,
) -> Api {
    let backups = Arc::clone(&state.backups);
    let root = state.data_dir.clone();
    spawn("host.backups", WorkClass::Foreground, async move {
        let ended = tokio::task::spawn_blocking(move || work(&root, &claim)).await;
        match ended {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!("the work with the backups ended: {error}"),
            Err(error) => tracing::warn!("the work with the backups ended: {error}"),
        }
    });
    blocking(state, move |root| describe(root, &backups).map(Answer)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Named {
    #[serde(default)]
    note: String,
}

pub(super) async fn take(
    State(state): State<VaultState>,
    admin: Admin,
    Json(named): Json<Named>,
) -> Api {
    let label: String = named.note.trim().chars().take(LONGEST_NOTE).collect();
    let state = noted(state, admin, "take a backup").await?;
    super::erase::no_erasure_waits(&state.data_dir)?;
    let claim = state.backups.claim()?;
    begin(state, claim, move |root, claim| {
        claim.take(root, Kind::Manual, &label, || true)
    })
    .await
}

/// Notes a decision about an opened data folder.
async fn noted(
    state: VaultState,
    admin: Admin,
    action: &'static str,
) -> Result<VaultState, Failure> {
    blocking(state.clone(), move |root| {
        opened(root)?;
        note(root, &admin, action).map(|()| Answer(Value::Null))
    })
    .await?;
    Ok(state)
}

pub(super) async fn check(State(state): State<VaultState>, admin: Admin) -> Api {
    let state = noted(state, admin, "check the backups").await?;
    let claim = state.backups.claim()?;
    begin(state, claim, |root, claim| {
        let _folder = claim.folder();
        let look = |watch: capsule::Watch<'_>| {
            let vault = start::opened(root).ok_or(CapsuleError::Stopped)?;
            open(root, &vault)?.check(watch)
        };
        claim.run(Work::Check, || true, look, counted).map(drop)
    })
    .await
}

pub(super) async fn forget(
    State(state): State<VaultState>,
    admin: Admin,
    RoutePath(id): RoutePath<String>,
) -> Api {
    let backups = Arc::clone(&state.backups);
    blocking(state, move |root| {
        let vault = opened(root)?;
        note(root, &admin, "delete a backup")?;
        {
            let claim = backups.claim()?;
            let _folder = claim.folder();
            let mut capsule = open(root, &vault)?;
            capsule.delete(&[id])?;
            backups.look(&capsule)?;
        }
        describe(root, &backups).map(Answer)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Elsewhere {
    folder: String,
    code: String,
}

/// Lists the backups in any folder, for a person who has their recovery code.
pub(super) async fn look_into(
    State(state): State<VaultState>,
    _: Admin,
    Json(place): Json<Elsewhere>,
) -> Api {
    blocking(state, move |_| {
        let code = Zeroizing::new(place.code);
        let capsule = Capsule::open_with_code(Path::new(place.folder.trim()), &code)?;
        let snapshots: Vec<Value> = capsule.snapshots()?.iter().rev().map(shown).collect();
        Ok(Answer(json!({"snapshots": snapshots})))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Restore {
    snapshot: String,
    folder: Option<String>,
    code: Option<String>,
}

/// Reads a backup into the data folder. The next start puts it in place.
pub(super) async fn restore(
    State(state): State<VaultState>,
    admin: Admin,
    Json(wanted): Json<Restore>,
) -> Api {
    let state = noted(state, admin, "bring a backup back").await?;
    super::erase::no_erasure_waits(&state.data_dir)?;
    let from = tokio::task::spawn_blocking({
        let root = state.data_dir.clone();
        let claim = state.backups.claim()?;
        move || -> Result<(Claim, Capsule, String), Failure> {
            let folder_free = claim.folder();
            let code = wanted.code.map(Zeroizing::new);
            let capsule = match (&wanted.folder, &code) {
                (Some(folder), Some(code)) => {
                    Capsule::open_with_code(Path::new(folder.trim()), code)?
                }
                (None, None) => open(&root, &*opened(&root)?)?,
                _ => {
                    return Err(Failure(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "another folder needs its recovery code".into(),
                    ))
                }
            };
            capsule.snapshot(&wanted.snapshot)?;
            drop(folder_free);
            Ok((claim, capsule, wanted.snapshot))
        }
    });
    let (claim, capsule, id) = from
        .await
        .map_err(|error| Failure::from(error.to_string()))??;
    begin(state, claim, move |root, claim| {
        let _folder = claim.folder();
        let read = |watch: capsule::Watch<'_>| {
            change_settings(root, |settings| settings.problem = None)?;
            capsule::stage(root, &capsule, &id, watch)
        };
        claim
            .run(Work::Restore, || true, read, |_| json!({}))
            .map(drop)
    })
    .await
}

pub(super) async fn call_off(State(state): State<VaultState>, admin: Admin) -> Api {
    let backups = Arc::clone(&state.backups);
    blocking(state, move |root| {
        note(root, &admin, "do not bring the backup back")?;
        {
            let _claim = backups.claim()?;
            capsule::withdraw(root)?;
        }
        change_settings(root, |settings| settings.problem = None)?;
        describe(root, &backups).map(Answer)
    })
    .await
}
