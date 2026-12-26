//! The part that runs: it listens while devices are turned on, keeps shared workspaces in step
//! and stops at once when it is turned off, a device is revoked or the network mode changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

use lattice_egress::proxy::PairedSocket;
use lattice_egress::text_models::TextModels;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_platform::review_queue::GovernanceState;
use lattice_platform_agent::governance::workflow_designer::WorkflowDesignerState;
use lattice_retrieval::search_api::RetrievalApiState;
use lattice_sync::exchange::{self, Report};
use lattice_sync::ledger::{Device, Ledger, Space};
use lattice_sync::link::{Door, Knock, Link};
use lattice_sync::selection::FileCache;
use lattice_sync::{Error, Id, Peers};
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};
use tokio::task::JoinSet;

use super::answers::Answers;
use super::knowledge::{graph_state, local_now, with_documents, Pass, Policy};
use super::meeting::{now, Meeting};
use super::settings::{device_key, KeyStore, Settings};

const LEDGER_FILE: &str = lattice_base::store::tables::state_files::DEVICE_LEDGER;
const FILES_FOLDER: &str = "device_files";
/// How often the service looks for local changes.
const LOOK: Duration = Duration::from_secs(5);
/// How long two devices rest between rounds when nothing changed here.
const REST: Duration = Duration::from_secs(60);
const LONGEST_REST: Duration = Duration::from_secs(600);
/// How often the whole workspace is compared, also when the graph reports no change.
const FULL_LOOK_SECONDS: i64 = 600;
/// How long to wait before listening is tried again.
const AGAIN: Duration = Duration::from_secs(10);
const MOST_VISITS: usize = 16;

/// Whether other devices can reach this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Off,
    On(SocketAddr),
    /// It is turned on and does not work, for the reason given.
    Blocked(String),
}

/// Why the settings did not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Invalid(&'static str),
    Storage(String),
}

/// How the last round with a device went.
#[derive(Debug, Clone, Default)]
pub struct LastRound {
    pub at: u64,
    pub ok: bool,
    pub relayed: bool,
    pub sent: usize,
    pub received: usize,
    pub error: Option<&'static str>,
}

/// When a device is due again.
#[derive(Debug, Clone)]
struct Due {
    at: Instant,
    rest: Duration,
    running: bool,
}

/// What other parts of the application the service works with.
pub struct Parts {
    pub data_dir: PathBuf,
    pub blobs: PathBuf,
    pub graph: GraphWriter,
    pub governance: GovernanceState,
    pub models: TextModels,
    pub designer: WorkflowDesignerState,
}

/// Paired devices of this installation.
pub struct Devices {
    pub(super) parts: Parts,
    pub(super) retrieval: OnceLock<Arc<RetrievalApiState>>,
    pub(super) keys: KeyStore,
    settings: Mutex<Settings>,
    ledger: Mutex<Option<Arc<Ledger>>>,
    /// Who may connect now. The gate of every new connection asks it.
    peers: Arc<RwLock<Peers>>,
    reach: Mutex<Reach>,
    door: Mutex<Option<Arc<Door>>>,
    pub(super) meeting: Arc<Meeting>,
    /// Counts changes of the settings.
    changed: watch::Sender<u64>,
    /// Counts changes of who is trusted.
    trust: watch::Sender<u64>,
    wake: Notify,
    /// One pass over the graph at a time.
    pass: tokio::sync::Mutex<HashMap<Id, String>>,
    due: Mutex<HashMap<Id, Due>>,
    rounds: Mutex<BTreeMap<Id, LastRound>>,
    pub(super) work: super::work::Desk,
}

pub(super) fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|held| held.into_inner())
}

/// A short word for a failure that a screen can translate.
pub fn code(error: Error) -> &'static str {
    match error {
        Error::Unreachable => "unreachable",
        Error::Denied => "denied",
        Error::Invalid => "invalid",
        Error::Conflict => "conflict",
        Error::Replay => "used",
        Error::Storage => "storage",
    }
}

/// What the owner reads when something did not work.
pub fn told(error: Error) -> String {
    match error {
        Error::Unreachable => "the device did not answer",
        Error::Denied => "the device did not agree",
        Error::Invalid => "the device sent something that is not valid",
        Error::Conflict => "the content contradicts itself",
        Error::Replay => "this was used before",
        Error::Storage => "the device ledger could not be read or written",
    }
    .into()
}

impl Devices {
    pub fn new(parts: Parts) -> Self {
        let settings = Settings::load(&parts.data_dir);
        let keys = KeyStore::of(&parts.data_dir);
        Self {
            parts,
            retrieval: OnceLock::new(),
            keys,
            settings: Mutex::new(settings),
            ledger: Mutex::default(),
            peers: Arc::default(),
            reach: Mutex::new(Reach::Off),
            door: Mutex::default(),
            meeting: Arc::default(),
            changed: watch::Sender::new(0),
            trust: watch::Sender::new(0),
            wake: Notify::new(),
            pass: tokio::sync::Mutex::default(),
            due: Mutex::default(),
            rounds: Mutex::default(),
            work: super::work::Desk::default(),
        }
    }

    /// Lets saved collections be searched. Only the first call counts.
    pub fn bind_retrieval(&self, retrieval: Arc<RetrievalApiState>) {
        // WHY: a second router of the same application searches the same graph.
        let _ = self.retrieval.set(retrieval);
    }

    pub fn settings(&self) -> Settings {
        held(&self.settings).clone()
    }

    /// Changes the settings once `agreed` took the old and the new ones.
    pub fn change_settings(
        &self,
        change: impl FnOnce(Settings) -> Result<Settings, &'static str>,
        agreed: impl FnOnce(&Settings, &Settings) -> Result<(), String>,
    ) -> Result<Settings, Refused> {
        let mut settings = held(&self.settings);
        let old = settings.clone();
        let new = change(old.clone()).map_err(Refused::Invalid)?;
        agreed(&old, &new).map_err(Refused::Storage)?;
        let saved = new.save(&self.parts.data_dir);
        if !new.enabled || saved.is_ok() {
            // WHY: turning devices off works at once, even when it cannot be written down.
            *settings = new.clone();
        }
        drop(settings);
        if old.listens_unlike(&new) {
            self.changed.send_modify(|count| *count += 1);
        }
        self.sync_now();
        saved.map_err(|error| Refused::Storage(error.to_string()))?;
        Ok(new)
    }

    pub fn reach(&self) -> Reach {
        held(&self.reach).clone()
    }

    pub fn rounds(&self) -> BTreeMap<Id, LastRound> {
        held(&self.rounds).clone()
    }

    pub fn files(&self) -> FileCache {
        let limit = self.settings().files_mb.saturating_mul(1024 * 1024);
        FileCache::new(self.parts.data_dir.join(FILES_FOLDER), limit)
    }

    /// The ledger, once devices were turned on here for the first time.
    pub fn existing_ledger(&self) -> Result<Option<Arc<Ledger>>, String> {
        if held(&self.ledger).is_none() && !self.parts.data_dir.join(LEDGER_FILE).exists() {
            return Ok(None);
        }
        self.ledger().map(Some)
    }

    pub fn ledger(&self) -> Result<Arc<Ledger>, String> {
        let mut slot = held(&self.ledger);
        if let Some(ledger) = &*slot {
            return Ok(Arc::clone(ledger));
        }
        let key = device_key(&self.keys)?;
        let path = self.parts.data_dir.join(LEDGER_FILE);
        let ledger = Arc::new(Ledger::open(&path, key).map_err(told)?);
        self.load_peers(&ledger).map_err(told)?;
        *slot = Some(Arc::clone(&ledger));
        Ok(ledger)
    }

    fn load_peers(&self, ledger: &Ledger) -> lattice_sync::Result<()> {
        let peers = ledger.peers()?;
        *self.peers.write().unwrap_or_else(|held| held.into_inner()) = peers;
        self.trust.send_modify(|count| *count += 1);
        Ok(())
    }

    pub fn peers(&self) -> Peers {
        let peers = self.peers.read().unwrap_or_else(|held| held.into_inner());
        peers.clone()
    }

    /// Reads again who is trusted. Connections of a device that is not any more end at once.
    pub fn trust_changed(&self, ledger: &Ledger) -> lattice_sync::Result<()> {
        self.load_peers(ledger)?;
        held(&self.due).clear();
        self.wake.notify_one();
        Ok(())
    }

    /// Asks for rounds with every device now.
    pub fn sync_now(&self) {
        for due in held(&self.due).values_mut() {
            due.at = Instant::now();
        }
        self.wake.notify_one();
    }

    pub fn door(&self) -> Option<Arc<Door>> {
        held(&self.door).clone()
    }

    /// Where other devices on the network find this one.
    pub fn own_addresses(&self) -> Vec<SocketAddr> {
        let Reach::On(address) = self.reach() else {
            return Vec::new();
        };
        if !address.ip().is_unspecified() {
            return vec![address];
        }
        network_address()
            .map(|own| SocketAddr::from((own, address.port())))
            .into_iter()
            .collect()
    }

    /// Runs until the task is dropped. While devices are off it only waits for that to change.
    pub async fn run(self: Arc<Self>) {
        let mut changed = self.changed.subscribe();
        loop {
            changed.borrow_and_update();
            let settings = self.settings();
            if !settings.enabled {
                self.now_is(Reach::Off);
                if changed.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let opened = self.open(settings).await;
            let blocked = match opened {
                Ok(door) => {
                    let _closing = Closing(&self, Arc::clone(&door));
                    tokio::select! {
                        () = self.serve(&door) => "the permission to use the network was withdrawn".into(),
                        _ = changed.changed() => continue,
                    }
                }
                Err(reason) => reason,
            };
            tracing::warn!("paired devices are not reachable: {blocked}");
            self.now_is(Reach::Blocked(blocked));
            tokio::select! {
                () = tokio::time::sleep(AGAIN) => {}
                _ = changed.changed() => {}
            }
        }
    }

    fn now_is(&self, reach: Reach) {
        *held(&self.reach) = reach;
    }

    async fn open(self: &Arc<Self>, settings: Settings) -> Result<Arc<Door>, String> {
        let devices = Arc::clone(self);
        let ledger = tokio::task::spawn_blocking(move || devices.ledger())
            .await
            .map_err(|error| error.to_string())??;
        let bind = SocketAddr::from((settings.address, settings.port));
        let socket = PairedSocket::open(bind).map_err(|error| error.to_string())?;
        let (peers, meeting) = (Arc::clone(&self.peers), Arc::clone(&self.meeting));
        let gate = move |id: Id| {
            let peers = peers.read().unwrap_or_else(|held| held.into_inner());
            peers.authorize(id).is_ok() || (!peers.is_revoked(id) && meeting.is_open())
        };
        let door = Door::open(socket, ledger.key().clone(), Arc::new(gate)).map_err(told)?;
        let address = door.local_addr().map_err(told)?;
        if settings.port == 0 {
            // WHY: paired devices remember the port, so the first one that was free stays.
            let mut settings = held(&self.settings);
            settings.port = address.port();
            if let Err(error) = settings.save(&self.parts.data_dir) {
                tracing::warn!("the port for paired devices could not be kept: {error}");
            }
        }
        let door = Arc::new(door);
        *held(&self.door) = Some(Arc::clone(&door));
        self.now_is(Reach::On(address));
        tracing::info!(%address, "listening for paired devices");
        Ok(door)
    }

    /// Answers and calls devices until the door closes. All of it ends when this is dropped.
    async fn serve(self: &Arc<Self>, door: &Arc<Door>) {
        let mut visits = JoinSet::new();
        let mut rounds = JoinSet::new();
        held(&self.due).clear();
        self.pass.lock().await.clear();
        let mut state = None;
        loop {
            tokio::select! {
                knock = door.knock() => match knock {
                    Some(knock) if visits.len() < MOST_VISITS => {
                        visits.spawn(Arc::clone(self).visited(knock));
                    }
                    Some(_) => {}
                    None => return,
                },
                Some(_) = visits.join_next() => {}
                Some(_) = rounds.join_next() => {}
                () = self.wake.notified() => {}
                () = tokio::time::sleep(LOOK) => {}
            }
            if door.is_closed() {
                return;
            }
            let graph = self.parts.graph.clone();
            let seen = tokio::task::spawn_blocking(move || graph_state(&graph)).await;
            let seen = seen.ok().flatten();
            let moved = state != seen;
            state = seen;
            for device in self.due_devices(moved) {
                rounds.spawn(Arc::clone(self).round(Arc::clone(door), device));
            }
        }
    }

    /// The devices whose turn it is. A local change makes all of them due that answered last time.
    fn due_devices(&self, moved: bool) -> Vec<Id> {
        let trusted: BTreeSet<Id> = self.peers().trusted().collect();
        let mut due = held(&self.due);
        due.retain(|id, _| trusted.contains(id));
        let at = Instant::now();
        let mut ready = Vec::new();
        for id in trusted {
            let entry = due.entry(id).or_insert(Due {
                at,
                rest: REST,
                running: false,
            });
            if !entry.running && (entry.at <= at || (moved && entry.rest == REST)) {
                entry.running = true;
                ready.push(id);
            }
        }
        ready
    }

    fn rest(&self, id: Id, ok: bool) {
        // WHY: two devices meet at a relay only when both come often.
        let ok = ok
            || self
                .settings()
                .relays
                .contains_key(&lattice_sync::hex_id(id));
        if let Some(due) = held(&self.due).get_mut(&id) {
            due.rest = if ok {
                REST
            } else {
                (due.rest * 2).min(LONGEST_REST)
            };
            due.at = Instant::now() + due.rest;
            due.running = false;
        }
    }

    /// Runs `work` until it is done or `device` is not trusted any more.
    async fn while_trusted<T>(
        &self,
        device: Id,
        work: impl std::future::Future<Output = lattice_sync::Result<T>>,
    ) -> lattice_sync::Result<T> {
        let mut trust = self.trust.subscribe();
        let ended = async {
            loop {
                trust.borrow_and_update();
                self.peers().authorize(device)?;
                trust.changed().await.map_err(|_| Error::Denied)?;
            }
        };
        tokio::select! {
            biased;
            ended = ended => ended,
            done = work => done,
        }
    }

    async fn visited(self: Arc<Self>, knock: Knock) {
        let Ok(link) = knock.admit().await else {
            return;
        };
        let peer = link.peer();
        let Ok(ledger) = self.ledger() else {
            return;
        };
        let answers = Answers {
            devices: Arc::clone(&self),
            ledger,
        };
        if self.peers().authorize(peer).is_ok() {
            let _: lattice_sync::Result<()> = self.while_trusted(peer, link.serve(&answers)).await;
            link.close();
            self.settle_and_log().await;
        } else {
            // WHY: a device that is not known yet may only pair, and every answer checks that.
            let _: lattice_sync::Result<()> = link.serve(&answers).await;
        }
    }

    async fn round(self: Arc<Self>, door: Arc<Door>, id: Id) {
        let mut relayed = false;
        let done = self.while_trusted(id, self.meet(&door, id, &mut relayed));
        let done = done.await;
        let ok = done.is_ok();
        let report = done.as_ref().ok().cloned().unwrap_or_default();
        let last = LastRound {
            at: now(),
            ok,
            relayed,
            sent: report.sent,
            received: report.received,
            error: done.err().map(code),
        };
        held(&self.rounds).insert(id, last);
        self.rest(id, ok);
    }

    /// One round with a device, directly or through its relay.
    async fn meet(
        self: &Arc<Self>,
        door: &Arc<Door>,
        id: Id,
        relayed: &mut bool,
    ) -> lattice_sync::Result<Report> {
        let ledger = self.ledger().map_err(|_| Error::Storage)?;
        self.settle().await?;
        let device = ledger.known(id)?;
        let name = self.settings().name;
        let report = match self.dial(door, &device).await {
            Ok(link) => {
                let report = exchange::round(&ledger, &link, &name).await;
                let kept = ledger.seen(id, link.address(), now());
                let runs = match &report {
                    Ok(_) => self.exchange_runs(&link).await,
                    Err(_) => Ok(()),
                };
                if let Err(error) = self.measure(&link).await {
                    tracing::debug!("the other device does not take work: {error}");
                }
                link.close();
                kept.and(runs).and(report)?
            }
            Err(error) => {
                let Some(room) = self.settings().relays.remove(&lattice_sync::hex_id(id)) else {
                    return Err(error);
                };
                *relayed = true;
                let report = self.meet_at_relay(&ledger, id, &room, &name).await?;
                ledger.seen(id, None, now())?;
                report
            }
        };
        self.settle().await?;
        Ok(report)
    }

    async fn dial(&self, door: &Door, device: &Device) -> lattice_sync::Result<Link> {
        let mut last = Err(Error::Unreachable);
        for address in &device.addresses {
            last = door.dial(*address, device.id).await;
            if last.is_ok() {
                break;
            }
        }
        last
    }

    /// A direct connection to a trusted device.
    pub async fn connect(&self, id: Id) -> lattice_sync::Result<Link> {
        self.peers().authorize(id)?;
        let ledger = self.ledger().map_err(|_| Error::Storage)?;
        let door = self.door().ok_or(Error::Unreachable)?;
        self.dial(&door, &ledger.known(id)?).await
    }

    /// [`Devices::settle`] after the ledger changed by itself.
    pub async fn settle_changed(self: &Arc<Self>) -> lattice_sync::Result<()> {
        self.pass.lock().await.clear();
        self.settle().await
    }

    pub(super) async fn settle_and_log(self: &Arc<Self>) {
        if let Err(error) = self.settle().await {
            tracing::warn!("shared workspaces could not be brought up to date: {error}");
        }
    }

    /// Brings the ledger and the graph of this device together.
    pub async fn settle(self: &Arc<Self>) -> lattice_sync::Result<()> {
        let ledger = self.ledger().map_err(|_| Error::Storage)?;
        let mut done = self.pass.lock().await;
        for space in ledger.spaces()? {
            let graph = self.parts.graph.clone();
            let state = tokio::task::spawn_blocking(move || graph_state(&graph))
                .await
                .map_err(|_| Error::Storage)?;
            let (_, waiting, conflicts) = ledger.tally(space.id)?;
            // WHY: some writers change only old tables, which the mark of the graph does not cover.
            let period = local_now().div_euclid(FULL_LOOK_SECONDS);
            let state = state.map(|state| format!("{state} {period} {}", space.policy));
            let same = state.is_some() && done.get(&space.id) == state.as_ref();
            if waiting == 0 && conflicts == 0 && same {
                continue;
            }
            let only = self.chosen(&space).await?;
            let pass = Pass {
                graph: self.parts.graph.clone(),
                governance: self.parts.governance.clone(),
                ledger: Arc::clone(&ledger),
                now: local_now(),
            };
            let id = space.id;
            tokio::task::spawn_blocking(move || pass.run(&space, only, !same))
                .await
                .map_err(|_| Error::Storage)??;
            match state {
                Some(state) => done.insert(id, state),
                None => done.remove(&id),
            };
        }
        Ok(())
    }

    /// The documents of the chosen collections, or nothing when everything is shared.
    pub(super) async fn chosen(
        &self,
        space: &Space,
    ) -> lattice_sync::Result<Option<BTreeSet<String>>> {
        let Some(collections) = Policy::of(space).collections else {
            return Ok(None);
        };
        let retrieval = self.retrieval.get().ok_or(Error::Storage)?;
        let mut found = BTreeSet::new();
        for id in collections {
            let nodes = lattice_retrieval::collections_api::found_nodes(
                retrieval,
                &space.owner,
                &space.workspace,
                &id,
            );
            // WHY: a collection that is gone or cannot be searched shares nothing.
            found.extend(nodes.await.unwrap_or_default());
        }
        let graph = self.parts.graph.clone();
        tokio::task::spawn_blocking(move || with_documents(&graph, found))
            .await
            .map_err(|_| Error::Storage)?
            .map(Some)
            .map_err(|_| Error::Storage)
    }

    pub fn describe_reach(&self) -> Value {
        match self.reach() {
            Reach::Off => json!({"state": "off"}),
            Reach::On(address) => json!({"state": "on", "address": address.to_string()}),
            Reach::Blocked(reason) => json!({"state": "blocked", "reason": reason}),
        }
    }
}

/// Closes the door for everybody when the service stops for any reason.
struct Closing<'a>(&'a Devices, Arc<Door>);

impl Drop for Closing<'_> {
    fn drop(&mut self) {
        self.1.close();
        *held(&self.0.door) = None;
        self.0.meeting.cancel();
        self.0.now_is(Reach::Off);
    }
}

/// The address of this computer on its network. Nothing is sent to find it.
pub(in crate::gateway) fn network_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // WHY: connecting a datagram socket only chooses a route, and this address is for documents.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(own) if !own.is_unspecified() => Some(own),
        _ => None,
    }
}
