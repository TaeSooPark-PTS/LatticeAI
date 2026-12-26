//! One agreement with the person: a window, and maybe the keys and the pointer
//! for it. It ends when either side says so.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};
use tokio::sync::oneshot;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::MessageStream;

use super::portal::{Granted, Portal, HOLD, REMOTE_DESKTOP, SCREEN_CAST, SESSION, SHORTCUTS, STOP};
use super::tokens::TokenStore;
use crate::{bus, stop};

/// Both questions together, each with its own limit inside.
const PATIENCE: Duration = Duration::from_secs(330);

/// What may be asked for here.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wanted {
    pub(crate) input: bool,
    pub(crate) key: bool,
}

type Listener = Box<dyn Fn() + Send + Sync>;

/// What the desktop told since the start.
#[derive(Default)]
pub(crate) struct Ties {
    ended: AtomicBool,
    held: AtomicBool,
    bound: AtomicBool,
    stops: AtomicBool,
    on_let_go: Mutex<Option<Listener>>,
}

impl Ties {
    pub(crate) fn has_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// Whether the person agreed to a key that allows clicks.
    pub(crate) fn has_key(&self) -> bool {
        self.bound.load(Ordering::SeqCst)
    }

    /// Whether the desktop listens for the shortcut that stops everything.
    pub(crate) fn has_stop(&self) -> bool {
        self.stops.load(Ordering::SeqCst) && !self.has_ended()
    }

    /// Whether the person holds that key now.
    pub(crate) fn key_is_held(&self) -> bool {
        self.held.load(Ordering::SeqCst) && !self.has_ended()
    }

    /// Calls `listener` whenever the key is let go or the sharing ends.
    pub(crate) fn when_let_go(&self, listener: impl Fn() + Send + Sync + 'static) {
        *self
            .on_let_go
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
    }

    fn let_go(&self) {
        let held = self.held.swap(false, Ordering::SeqCst);
        if held || self.has_ended() {
            let listener = self
                .on_let_go
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(listener) = listener.as_ref() {
                listener();
            }
        }
    }

    fn end(&self) {
        if !self.ended.swap(true, Ordering::SeqCst) {
            self.let_go();
        }
    }
}

/// Keeps the agreement alive. Dropping it ends the sharing.
pub(crate) struct Agreement {
    pub(crate) ties: Arc<Ties>,
    stop: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl Agreement {
    /// Something that ends the sharing from anywhere.
    pub(crate) fn end(&self) -> impl Fn() + Send + Sync + 'static {
        let (ties, stop) = (self.ties.clone(), self.stop.clone());
        move || {
            stop.lock().unwrap_or_else(PoisonError::into_inner).take();
            ties.end();
        }
    }
}

struct Running {
    portal: Portal,
    window: OwnedObjectPath,
    keys: Option<OwnedObjectPath>,
    ends: MessageStream,
    presses: Option<MessageStream>,
}

async fn start(
    wanted: Wanted,
    tokens: &dyn TokenStore,
    ties: &Ties,
) -> HarnessResult<(Running, Granted)> {
    let mut portal = Portal::open().await?;
    let ends = bus::signals(&portal.bus, &portal.owner, SESSION).await?;
    let interface = if wanted.input {
        REMOTE_DESKTOP
    } else {
        SCREEN_CAST
    };
    let window = portal.session(interface).await?;
    let granted = portal.share(&window, wanted.input, tokens.take()).await?;
    if let Some(token) = &granted.token {
        tokens.keep(token)?;
    }
    let mut running = Running {
        portal,
        window,
        keys: None,
        ends,
        presses: None,
    };
    if wanted.key && granted.input.is_some() {
        running.presses =
            Some(bus::signals(&running.portal.bus, &running.portal.owner, SHORTCUTS).await?);
        if let Ok(session) = running.portal.session(SHORTCUTS).await {
            let keys = running.portal.keys(&session).await.unwrap_or_default();
            ties.bound.store(keys.hold, Ordering::SeqCst);
            ties.stops.store(keys.stop, Ordering::SeqCst);
            running.keys = Some(session);
        }
    }
    Ok((running, granted))
}

type Press = (
    OwnedObjectPath,
    String,
    u64,
    std::collections::HashMap<String, OwnedValue>,
);

async fn press(presses: &mut Option<MessageStream>) -> Option<zbus::Message> {
    match presses {
        Some(presses) => bus::next(presses).await,
        None => std::future::pending().await,
    }
}

async fn listen(running: &mut Running, ties: &Ties) {
    loop {
        tokio::select! {
            end = bus::next(&mut running.ends) => {
                let Some(end) = end else { return };
                let header = end.header();
                let from = header.path().map(|path| path.as_str()).unwrap_or("");
                if header.member().is_none_or(|name| name != "Closed") {
                    continue;
                }
                if from == running.window.as_str() {
                    return;
                }
                if running.keys.as_ref().is_some_and(|keys| keys.as_str() == from) {
                    ties.bound.store(false, Ordering::SeqCst);
                    ties.stops.store(false, Ordering::SeqCst);
                    ties.let_go();
                }
            }
            press = press(&mut running.presses) => {
                let Some(press) = press else { return };
                let Ok((session, id, _, _)) = press.body().deserialize::<Press>() else {
                    continue;
                };
                if Some(&session) != running.keys.as_ref() {
                    continue;
                }
                let header = press.header();
                let act = header.member().map(|name| name.as_str());
                match (id.as_str(), act) {
                    (HOLD, Some("Activated")) => ties.held.store(true, Ordering::SeqCst),
                    (HOLD, Some("Deactivated")) => ties.let_go(),
                    (STOP, Some("Activated")) => {
                        stop::pressed();
                        ties.let_go();
                    }
                    _ => {}
                }
            }
        }
    }
}

impl Agreement {
    /// Asks the person and waits for the answer.
    pub(crate) fn ask(
        wanted: Wanted,
        tokens: Arc<dyn TokenStore>,
    ) -> HarnessResult<(Self, Granted)> {
        let ties = Arc::new(Ties::default());
        let own = ties.clone();
        let (stop, stopped) = oneshot::channel::<()>();
        let (tell, told) = sync_channel(1);
        thread::Builder::new()
            .name("lattice-portal".into())
            .spawn(move || {
                let runtime = match bus::runtime() {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = tell.send(Err(error));
                        return;
                    }
                };
                runtime.block_on(async {
                    let mut running = match start(wanted, tokens.as_ref(), &own).await {
                        Ok((running, granted)) => {
                            let _ = tell.send(Ok(granted));
                            running
                        }
                        Err(error) => {
                            let _ = tell.send(Err(error));
                            return;
                        }
                    };
                    tokio::select! {
                        () = listen(&mut running, &own) => {}
                        _ = stopped => {}
                    }
                    own.end();
                    for session in [&running.window].into_iter().chain(&running.keys) {
                        let _ = running.portal.close(session, SESSION).await;
                    }
                });
                own.end();
            })
            .map_err(|error| HarnessError::internal(format!("start the portal: {error}")))?;
        let granted = told.recv_timeout(PATIENCE).map_err(|_| {
            HarnessError::denied("screen_share", "the desktop did not answer in time")
        })??;
        let stop = Arc::new(Mutex::new(Some(stop)));
        Ok((Self { ties, stop }, granted))
    }
}
