//! Notices what the person turned on, keeps it for a day at most and proposes what repeats.
//!
//! Nothing here knows the graph. What is noticed goes to the store of perceptions, and from there
//! only into the reviews of the memory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lattice_auth::governance::policy::DefaultPolicyEngine;
use lattice_base::resource::tasks::TaskRegistry;
use lattice_base::resource::{grid_wait, EcoScheduler};
use lattice_base::runtime::{lock, sha256_bytes};
use lattice_base::store::perception::{Kind, Noticed, Perception, PerceptionStore, Source};
use lattice_base::store::tables::state_files::PERCEPTION;
use lattice_computer::clipboard::Clipboard;
use lattice_control_core::grab::sensitive_app;
use lattice_control_core::protocol::{
    CaptureQuery, CapturedPicture, ControlObservation, ControlPort, ObserveQuery,
};
use lattice_control_core::AtomicKillSwitch;
use lattice_harness::memory::{Proposal, SqliteMemoryStore};
use lattice_harness_api::computer::{CaptureRequest, KillSwitch};
use lattice_harness_api::memory::{ConsolidationReport, MemoryKind, MemoryTier};
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, PolicyDecision, PolicyEngine, ProcessRole,
};
use serde_json::Value;
use tokio::sync::Notify;

use super::filter;
use super::settings::Settings;

/// Between two looks at the desktop, and between two deletions of what has expired.
const LOOK: Duration = Duration::from_secs(30);
const CLIPBOARD_POLL: Duration = Duration::from_secs(1);
/// The shortest time between two passes over the memory.
const CONSOLIDATE_EVERY: Duration = Duration::from_secs(60 * 60);
/// So often must a text come back within its time before it is proposed.
pub const REPEATS: u32 = 3;
/// More proposals from the screen do not wait at once, so that a person can keep up.
const MOST_WAITING: usize = 20;
pub const SCREEN_REASON: &str = "screen_repeated";

/// Opens a way to the desktop. It is closed again when nothing looks any more.
pub type Eyes = Box<dyn Fn() -> Arc<dyn ControlPort> + Send + Sync>;

/// What one look or one copy led to, as a code that the screen explains.
pub type Outcome = &'static str;

/// The longest side of a picture that a small vision model gets.
const EYE_EDGE_PX: u32 = 896;
const TEXT_EDGE_PX: u32 = 1440;

/// What was in front when a person asked about it.
pub struct Seen {
    pub app: String,
    pub title: String,
    pub picture: CapturedPicture,
}

pub struct Parts {
    pub data_dir: PathBuf,
    pub policy: DefaultPolicyEngine,
    pub switch: AtomicKillSwitch,
    pub eyes: Eyes,
    pub clipboard: Box<dyn Clipboard>,
}

pub struct Observation {
    pub(super) parts: Parts,
    settings: Mutex<Settings>,
    /// Held while something is written, so that turning a source off also stops what is under way.
    writing: Mutex<()>,
    changed: Notify,
    store: Mutex<Option<Arc<PerceptionStore>>>,
    memory: Mutex<Option<Arc<SqliteMemoryStore>>>,
    last: Mutex<BTreeMap<Source, Outcome>>,
}

fn now_ms() -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(now.as_millis()).unwrap_or(i64::MAX)
}

fn told(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl Observation {
    pub fn new(parts: Parts) -> Self {
        Self {
            settings: Mutex::new(Settings::load(&parts.data_dir)),
            parts,
            writing: Mutex::default(),
            changed: Notify::new(),
            store: Mutex::default(),
            memory: Mutex::default(),
            last: Mutex::default(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.parts.data_dir
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn last(&self) -> BTreeMap<Source, Outcome> {
        lock(&self.last).clone()
    }

    pub(super) fn mark(&self, source: Source, outcome: Outcome) {
        lock(&self.last).insert(source, outcome);
    }

    /// Saves the settings and deletes what the sources that were turned off had noticed.
    pub fn change(&self, new: Settings) -> Result<Settings, String> {
        let new = new.checked();
        let _writing = lock(&self.writing);
        new.save(&self.parts.data_dir).map_err(told)?;
        let old = std::mem::replace(&mut *lock(&self.settings), new.clone());
        if new.clipboard && !old.clipboard {
            self.parts.clipboard.ask_again();
        }
        for source in Source::ALL {
            if old.notices(source) && !new.notices(source) {
                lock(&self.last).remove(&source);
                if let Some(store) = self.existing()? {
                    store.clear(Some(source)).map_err(told)?;
                }
            }
        }
        self.changed.notify_waiters();
        Ok(new)
    }

    fn store(&self) -> Result<Arc<PerceptionStore>, String> {
        let mut store = lock(&self.store);
        if let Some(store) = &*store {
            return Ok(Arc::clone(store));
        }
        let opened = PerceptionStore::open(&self.parts.data_dir.join(PERCEPTION), now_ms())
            .map(Arc::new)
            .map_err(told)?;
        *store = Some(Arc::clone(&opened));
        Ok(opened)
    }

    /// The store, when anything was ever noticed.
    pub fn existing(&self) -> Result<Option<Arc<PerceptionStore>>, String> {
        if self.parts.data_dir.join(PERCEPTION).exists() {
            self.store().map(Some)
        } else {
            Ok(None)
        }
    }

    pub fn memory(&self) -> Result<Arc<SqliteMemoryStore>, String> {
        let mut memory = lock(&self.memory);
        if let Some(memory) = &*memory {
            return Ok(Arc::clone(memory));
        }
        let opened = SqliteMemoryStore::open_in(&self.parts.data_dir)
            .map(Arc::new)
            .map_err(told)?;
        *memory = Some(Arc::clone(&opened));
        Ok(opened)
    }

    pub fn find(
        &self,
        source: Option<Source>,
        query: &str,
        most: usize,
    ) -> Result<Vec<Perception>, String> {
        self.existing()?.map_or(Ok(Vec::new()), |store| {
            store.find(source, query, most, now_ms()).map_err(told)
        })
    }

    pub fn counts(&self) -> Result<Vec<(Source, u32)>, String> {
        self.existing()?
            .map_or(Ok(Vec::new()), |store| store.counts(now_ms()).map_err(told))
    }

    /// Keeps a text of a source that is on, when the filter lets it pass.
    pub(super) fn keep(
        &self,
        source: Source,
        kind: Kind,
        app: &str,
        text: &str,
    ) -> Result<Outcome, String> {
        let Some(text) = filter::clean(source, text) else {
            return Ok("dropped");
        };
        let _writing = lock(&self.writing);
        let settings = self.settings();
        if !settings.notices(source) {
            return Ok("off");
        }
        if settings.excludes(app) || settings.excludes(&text) {
            return Ok("excluded");
        }
        let noticed = Noticed {
            source,
            kind,
            app,
            text: &text,
        };
        let kept = self
            .store()?
            .note(noticed, settings.hours, now_ms())
            .map_err(told)?;
        Ok(if kept.is_some() { "kept" } else { "dropped" })
    }

    /// Whether a person stopped everything that touches or reads the desktop.
    pub(super) fn is_stopped(&self) -> bool {
        self.parts.switch.engaged()
    }

    /// Takes a command that the shell of the person reported.
    pub fn typed(&self, command: &str) -> Result<Outcome, String> {
        let outcome = self.keep(Source::Terminal, Kind::Text, "", command)?;
        if outcome != "off" {
            self.mark(Source::Terminal, outcome);
        }
        Ok(outcome)
    }

    pub(super) fn is_off_limits(&self, app: &str, title: &str) -> bool {
        let settings = self.settings();
        sensitive_app(app)
            || (!title.is_empty() && sensitive_app(title))
            || filter::is_own(app, title)
            || filter::is_private_window(title)
            || settings.excludes(app)
            || settings.excludes(title)
    }

    /// Reads the text of the application that was `seen`, or tells why it may not.
    async fn picture_of(
        &self,
        eyes: &dyn ControlPort,
        seen: &ControlObservation,
        epoch: u64,
        with_pixels: bool,
    ) -> Result<Result<CapturedPicture, Outcome>, String> {
        let allowed = self.parts.policy.evaluate(&ActionRequest {
            actor: ProcessRole::ComputerUseAgent,
            run_id: None,
            autonomy: AutonomyMode::Strict,
            kind: ActionKind::ScreenCapture {
                app_bundle_id: seen.app.clone(),
                full_screen: false,
            },
            context: Value::Null,
        });
        if !seen.complete || allowed != PolicyDecision::Allow {
            return Ok(Err("excluded"));
        }
        let picture = eyes
            .capture(CaptureQuery {
                request: CaptureRequest {
                    app_bundle_id: Some(seen.app.clone()),
                    region: None,
                    max_edge_px: if with_pixels {
                        EYE_EDGE_PX
                    } else {
                        TEXT_EDGE_PX
                    },
                    previous: None,
                    redact_secure: true,
                },
                picture: with_pixels,
            })
            .await
            .map_err(told)?;
        let after = eyes
            .observe(ObserveQuery { event: None })
            .await
            .map_err(told)?;
        // WHY: another window may have come to the front, and its text would be on the picture.
        if after.app != seen.app
            || after.surface_generation != seen.surface_generation
            || self.parts.switch.aborted(epoch)
        {
            return Ok(Err("moved"));
        }
        Ok(Ok(picture))
    }

    /// Reads the application in front once for a question of the person. Nothing of it is kept.
    ///
    /// What is never noticed is not read for a question either.
    pub async fn read(&self, eyes: &dyn ControlPort) -> Result<Result<Seen, Outcome>, String> {
        self.read_front(eyes, false).await
    }

    /// The same window once more, now with its masked pixels.
    ///
    /// They are for a model on this device and stay in memory.
    pub async fn read_pixels(
        &self,
        eyes: &dyn ControlPort,
        before: &Seen,
    ) -> Result<Result<String, Outcome>, String> {
        Ok(self.read_front(eyes, true).await?.and_then(|seen| {
            if (&seen.app, &seen.title) != (&before.app, &before.title) {
                return Err("moved");
            }
            seen.picture.png_base64.ok_or("unavailable")
        }))
    }

    async fn read_front(
        &self,
        eyes: &dyn ControlPort,
        with_pixels: bool,
    ) -> Result<Result<Seen, Outcome>, String> {
        let epoch = self.parts.switch.engagements();
        if self.parts.switch.aborted(epoch) {
            return Ok(Err("stopped"));
        }
        let seen = eyes
            .observe(ObserveQuery { event: None })
            .await
            .map_err(told)?;
        if filter::is_own(&seen.app, &seen.title) {
            return Ok(Err("own"));
        }
        if seen.sensitive.is_some() || self.is_off_limits(&seen.app, &seen.title) {
            return Ok(Err("excluded"));
        }
        Ok(self
            .picture_of(eyes, &seen, epoch, with_pixels)
            .await?
            .map(|picture| Seen {
                app: seen.app,
                title: seen.title,
                picture,
            }))
    }

    /// Waits until the settings change.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }

    /// Looks once at the application in front.
    pub async fn look(&self, eyes: &dyn ControlPort) -> Result<(), String> {
        let settings = self.settings();
        let mark = |screen: Outcome, browser: Outcome| {
            for (source, outcome) in [(Source::Screen, screen), (Source::Browser, browser)] {
                if settings.notices(source) {
                    self.mark(source, outcome);
                }
            }
        };
        let epoch = self.parts.switch.engagements();
        if self.parts.switch.aborted(epoch) {
            mark("stopped", "stopped");
            return Ok(());
        }
        let ask = || eyes.observe(ObserveQuery { event: None });
        let seen = match ask().await {
            Ok(seen) => seen,
            Err(error) => {
                mark("unavailable", "unavailable");
                return Err(told(error));
            }
        };
        if seen.sensitive.is_some() || self.is_off_limits(&seen.app, &seen.title) {
            mark("excluded", "excluded");
            return Ok(());
        }
        if settings.browser {
            let outcome = if filter::is_browser(&seen.app) && !seen.title.trim().is_empty() {
                self.keep(Source::Browser, Kind::Text, &seen.app, &seen.title)?
            } else {
                "nothing"
            };
            self.mark(Source::Browser, outcome);
        }
        if !settings.screen {
            return Ok(());
        }
        let picture = match self.picture_of(eyes, &seen, epoch, false).await {
            Ok(Ok(picture)) => picture,
            Ok(Err(outcome)) => {
                self.mark(Source::Screen, outcome);
                return Ok(());
            }
            Err(error) => {
                self.mark(Source::Screen, "unavailable");
                return Err(error);
            }
        };
        let mut outcome = "nothing";
        for line in filter::lines(&picture) {
            if let Some(kind) = filter::candidate(&line) {
                if self.keep(Source::Screen, kind, &seen.app, &line)? == "kept" {
                    outcome = "kept";
                }
            }
        }
        self.mark(Source::Screen, outcome);
        self.propose_repeated().await
    }

    /// Hands facts and preferences that came back often enough to the reviews.
    pub async fn propose_repeated(&self) -> Result<(), String> {
        let Some(store) = self.existing()? else {
            return Ok(());
        };
        let found = store
            .repeated(Source::Screen, REPEATS, now_ms())
            .map_err(told)?;
        if found.is_empty() {
            return Ok(());
        }
        let memory = self.memory()?;
        let waiting = memory
            .pending_reviews()
            .map_err(told)?
            .iter()
            .filter(|review| review.reason == SCREEN_REASON)
            .count();
        for item in found.iter().take(MOST_WAITING.saturating_sub(waiting)) {
            let words = item.text.to_lowercase();
            let proposal = Proposal {
                text: item.text.clone(),
                tier: MemoryTier::Semantic,
                kind: match item.kind {
                    Kind::Preference => MemoryKind::Preference,
                    Kind::Fact | Kind::Text => MemoryKind::Fact,
                },
                tags: vec!["screen".into()],
                reason: SCREEN_REASON,
                origin: format!("screen:{}", sha256_bytes(words.as_bytes())),
            };
            if let Err(error) = memory.propose(proposal).await {
                tracing::debug!("a text of the screen cannot be a memory: {error}");
            }
            store.proposed(item.id).map_err(told)?;
        }
        Ok(())
    }

    /// Takes what was copied since `last`. `before` is the application that was in front then.
    pub fn copied(&self, last: &mut Option<i64>, before: &mut Option<String>) {
        let clipboard = &self.parts.clipboard;
        let change = clipboard.change();
        let front = clipboard.front();
        let earlier = std::mem::replace(before, front.clone());
        if change == *last || self.parts.switch.engaged() {
            return;
        }
        *last = change;
        // WHY: a password manager can be gone from the front before this runs.
        let hidden = [&earlier, &front]
            .into_iter()
            .any(|app| app.as_deref().is_none_or(|app| self.is_off_limits(app, "")));
        if hidden {
            self.mark(Source::Clipboard, "excluded");
            return;
        }
        let text = clipboard.text();
        let outcome = match text {
            Some(text) if clipboard.change() == change => {
                let app = front.unwrap_or_default();
                self.keep(Source::Clipboard, Kind::Text, &app, &text)
            }
            _ => Ok("dropped"),
        };
        match outcome {
            Ok(outcome) => self.mark(Source::Clipboard, outcome),
            Err(error) => tracing::warn!("a copied text could not be kept: {error}"),
        }
    }

    async fn follow_clipboard(self: &Arc<Self>) {
        loop {
            if !self.settings().clipboard {
                self.changed_or(LOOK).await;
                continue;
            }
            let this = Arc::clone(self);
            // WHY: what was copied before the person turned this on is not taken.
            let mut place = (this.parts.clipboard.change(), this.parts.clipboard.front());
            while self.settings().clipboard {
                tokio::time::sleep(CLIPBOARD_POLL).await;
                let this = Arc::clone(self);
                let polled = tokio::task::spawn_blocking(move || {
                    this.copied(&mut place.0, &mut place.1);
                    place
                });
                match polled.await {
                    Ok(next) => place = next,
                    Err(error) => {
                        tracing::warn!("the clipboard is no longer followed: {error}");
                        return;
                    }
                }
            }
        }
    }

    async fn changed_or(&self, wait: Duration) {
        tokio::select! {
            () = grid_wait(wait) => {}
            () = self.changed.notified() => {}
        }
    }

    async fn follow_desktop(&self) {
        let mut eyes: Option<Arc<dyn ControlPort>> = None;
        loop {
            let expired = self.existing().and_then(|store| {
                store.map_or(Ok(0), |store| store.expire(now_ms()).map_err(told))
            });
            if let Err(error) = expired {
                tracing::warn!("what was noticed could not be deleted in time: {error}");
            }
            self.changed_or(LOOK).await;
            let settings = self.settings();
            if !settings.screen && !settings.browser {
                eyes = None;
                continue;
            }
            let looking = Arc::clone(eyes.get_or_insert_with(|| (self.parts.eyes)()));
            if let Err(error) = self.look(looking.as_ref()).await {
                tracing::debug!("the desktop could not be looked at: {error}");
            }
        }
    }

    /// Runs for as long as the application does.
    pub async fn run(self: Arc<Self>) {
        tokio::join!(self.follow_desktop(), self.follow_clipboard());
    }

    /// Goes over the memory once and proposes what repeated itself.
    pub async fn consolidate(&self) -> Result<ConsolidationReport, String> {
        self.memory()?.consolidate_layers(0).await.map_err(told)
    }

    /// Goes over the memory while nobody needs the machine, and never at another time.
    pub async fn consolidate_when_idle(self: Arc<Self>) {
        let idle = || EcoScheduler::process().maintenance_ok(TaskRegistry::process().quiet_for());
        self.consolidate_whenever(LOOK, CONSOLIDATE_EVERY, idle)
            .await;
    }

    async fn consolidate_whenever(
        &self,
        check: Duration,
        every: Duration,
        idle: impl Fn() -> bool,
    ) {
        let mut last: Option<Instant> = None;
        loop {
            grid_wait(check).await;
            if last.is_some_and(|last| last.elapsed() < every)
                || !self.settings().consolidate
                || !idle()
            {
                continue;
            }
            last = Some(Instant::now());
            if let Err(error) = self.consolidate().await {
                tracing::warn!("the memory could not be tidied: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests;
