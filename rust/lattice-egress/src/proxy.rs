//! The one way out of this machine.
//!
//! Every request to another machine passes these steps, and is refused at the
//! first that fails: the static rule of its purpose, the mode of the user, the
//! join of private data with untrusted input, the search for secrets, the
//! permit, and the record. Only then does it reach a connection, which belongs
//! to this process or to `lattice-egressd`. A proxy that uses the daemon never
//! opens a connection of its own.

mod datagram;
mod inspect;
mod journal;
mod open;
mod org;
mod socket;
mod tunnel;
mod wire;

use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_base::runtime::lock;
use reqwest::header::{AUTHORIZATION, COOKIE, LOCATION, PROXY_AUTHORIZATION};
use reqwest::{Method, Request, Response, Url};

use crate::client::{DispatchStatus, Error};
use crate::credentials::Vault;
use crate::dial::{head_bytes, Call, Dialer};
use crate::egressd::{Egressd, EgressdProgram, Revocation};
use crate::fault::{Fault, FaultKind};
use crate::http_client::{may_follow, HttpPurpose, Redirects, Shape, MAX_REDIRECTS};
use crate::permit::{
    EgressPermit, EgressScope, Lease, PermitDesk, PermitRefusal, PolicyChange, MAX_PERMIT_TTL,
};
use crate::policy::{self, EgressDenied, Hosts, Refusal, Rule};

use inspect::{inspect, Source};
use open::{guarded, Held, Registry};

pub use datagram::PairedSocket;
pub use journal::{
    ChainJournal, ChainLink, EgressAction, EgressEvent, EgressJournal, JournalError,
};
pub use open::Disclosure;
pub use socket::{EgressSocket, SocketMessage};
pub(crate) use tunnel::EgressTunnel;
pub use tunnel::{open_relay, RelayStream};
pub use wire::EgressWire;

/// Content above this size is searched on a thread that may block.
const SEARCHED_IN_PLACE: usize = 64 * 1024;

/// What a request was made from.
///
/// Private data together with input that nobody vouches for never leaves the
/// machine, because the input may have asked for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Carried {
    pub private_data: bool,
    pub tainted_input: bool,
}

impl Carried {
    /// Whether a request made from this would take private data to where the input wants it.
    pub fn stays_here(self) -> bool {
        self.private_data && self.tainted_input
    }

    pub(crate) fn and(self, other: Self) -> Self {
        Self {
            private_data: self.private_data || other.private_data,
            tainted_input: self.tainted_input || other.tainted_input,
        }
    }
}

tokio::task_local! {
    static CARRIED: Carried;
}

/// Declares what every request of `work` is made from, so that code in between need not pass it on.
///
/// Work that `work` starts on another task is not covered.
pub async fn with_carried<T>(carried: Carried, work: impl Future<Output = T>) -> T {
    CARRIED.scope(carried.and(carried_here()), work).await
}

/// What the work around the caller is made from, as [`with_carried`] declared it.
pub fn carried_here() -> Carried {
    CARRIED.try_with(|carried| *carried).unwrap_or_default()
}

/// One request with all that the proxy judges it by.
pub(crate) struct Passage {
    pub(crate) shape: Shape,
    pub(crate) request: Request,
    pub(crate) credential: Option<String>,
    pub(crate) permit: Option<EgressPermit>,
    pub(crate) carried: Carried,
}

enum Route {
    Direct(Dialer),
    Daemon(Box<Egressd>),
}

/// What a withdrawal of permits did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withdrawal {
    /// What had been sent on the connections that were closed.
    pub disclosed: Vec<Disclosure>,
    /// How the daemon ended, when there is one.
    pub daemon: Option<Revocation>,
    pub elapsed: Duration,
    /// Whether the journal kept a record of it.
    pub recorded: bool,
}

/// Sends every request that leaves this machine.
pub struct OutboundProxy {
    desk: Arc<PermitDesk>,
    vault: Arc<Vault>,
    journal: Arc<dyn EgressJournal>,
    route: Route,
    open: Arc<Registry>,
}

impl fmt::Debug for OutboundProxy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OutboundProxy")
            .field("policy_epoch", &self.desk.policy_epoch())
            .field("daemon", &matches!(self.route, Route::Daemon(_)))
            .finish_non_exhaustive()
    }
}

impl OutboundProxy {
    /// A proxy with connections of its own.
    pub fn direct(
        desk: Arc<PermitDesk>,
        vault: Arc<Vault>,
        journal: Arc<dyn EgressJournal>,
    ) -> Self {
        Self::on(Route::Direct(Dialer::default()), desk, vault, journal)
    }

    /// A proxy whose connections all belong to `lattice-egressd`.
    pub fn through_daemon(
        program: EgressdProgram,
        desk: Arc<PermitDesk>,
        vault: Arc<Vault>,
        journal: Arc<dyn EgressJournal>,
    ) -> Self {
        let daemon = Egressd::new(program, Arc::clone(&desk), Arc::clone(&vault));
        Self::on(Route::Daemon(Box::new(daemon)), desk, vault, journal)
    }

    fn on(
        route: Route,
        desk: Arc<PermitDesk>,
        vault: Arc<Vault>,
        journal: Arc<dyn EgressJournal>,
    ) -> Self {
        Self {
            desk,
            vault,
            journal,
            route,
            open: Arc::default(),
        }
    }

    pub fn desk(&self) -> &PermitDesk {
        &self.desk
    }

    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    /// Applies a change of the user's rules. When it withdraws permits, every
    /// connection is closed before this returns.
    ///
    /// Await it to its end: the daemon is told by this call.
    pub async fn apply(&self, change: PolicyChange) -> Option<Withdrawal> {
        let began = Instant::now();
        if !self.desk.apply(change) {
            return None;
        }
        let disclosed = self.cut();
        let daemon = match &self.route {
            Route::Direct(_) => None,
            Route::Daemon(daemon) => Some(daemon.revoke().await),
        };
        let elapsed = began.elapsed();
        let bytes = disclosed
            .iter()
            .fold(0u64, |sum, sent| sum.saturating_add(sent.bytes));
        let event = EgressEvent {
            action: EgressAction::Revocation,
            purpose: "",
            origin: String::new(),
            method: String::new(),
            permit: None,
            policy_epoch: self.desk.policy_epoch(),
            bytes,
            redactions: 0,
            detail: format!("{change:?}, {} connections closed", disclosed.len()),
        };
        Some(Withdrawal {
            disclosed,
            daemon,
            elapsed,
            recorded: self.record(event).await.is_ok(),
        })
    }

    /// Closes the connections of this process.
    fn cut(&self) -> Vec<Disclosure> {
        let disclosed = self.open.cut_all();
        if let Route::Direct(dialer) = &self.route {
            dialer.forget();
        }
        disclosed
    }

    async fn record(&self, event: EgressEvent) -> Result<(), Refusal> {
        let journal = Arc::clone(&self.journal);
        let kept = tokio::task::spawn_blocking(move || journal.record(&event)).await;
        match kept {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) | Err(_) => Err(Refusal::Unrecorded),
        }
    }

    /// Sends a request that its client already judged, and follows redirects
    /// to other origins one permit and one record at a time.
    pub(crate) async fn send(
        &self,
        mut passage: Passage,
        mut dispatch: Option<&DispatchStatus>,
    ) -> Result<Response, Error> {
        let elsewhere = Rule::of(passage.shape.purpose).hosts == Hosts::Any
            && passage.shape.redirects == Redirects::Follow;
        if !elsewhere {
            return self.pass(passage, Source::Caller, dispatch).await;
        }
        passage.shape.redirects = Redirects::Refuse;
        let limit = passage.request.timeout().copied().or(passage.shape.timeout);
        let began = Instant::now();
        let mut source = Source::Caller;
        for _ in 0..=MAX_REDIRECTS {
            if let Some(limit) = limit {
                let left = limit.saturating_sub(began.elapsed());
                *passage.request.timeout_mut() = Some(left);
            }
            let mut next = Passage {
                shape: passage.shape.clone(),
                request: Request::new(
                    passage.request.method().clone(),
                    passage.request.url().clone(),
                ),
                credential: passage.credential.clone(),
                permit: None,
                carried: passage.carried,
            };
            *next.request.headers_mut() = passage.request.headers().clone();
            let response = self.pass(passage, source, dispatch.take()).await?;
            let Some(url) = target(&response)? else {
                return Ok(response);
            };
            let from = next.request.url().clone();
            if !may_follow(next.shape.purpose, &from, &url, next.shape.local_only) {
                return Err(
                    stray("the redirect leaves the hosts approved for this purpose").into(),
                );
            }
            if policy::origin(&from) != policy::origin(&url) {
                for name in [AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION] {
                    next.request.headers_mut().remove(name);
                }
                next.credential = None;
            }
            *next.request.url_mut() = url;
            passage = next;
            source = Source::Server;
        }
        Err(stray("too many redirects").into())
    }

    async fn pass(
        &self,
        passage: Passage,
        source: Source,
        dispatch: Option<&DispatchStatus>,
    ) -> Result<Response, Error> {
        let Admitted {
            call,
            permit,
            lease,
            held,
        } = self.admit(passage, source).await?;
        let response = DispatchStatus::track(dispatch, async {
            match &self.route {
                Route::Daemon(daemon) => daemon
                    .send(call, &permit, &lease)
                    .await
                    .map_err(Error::from),
                Route::Direct(dialer) => self.dial(dialer, call, &lease).await,
            }
        })
        .await?;
        Ok(guarded(response, held)?)
    }

    async fn dial(
        &self,
        dialer: &Dialer,
        mut call: Call,
        lease: &Lease,
    ) -> Result<Response, Error> {
        if let Some(name) = &call.credential {
            let url = call.request.url().clone();
            let purpose = call.shape.purpose;
            self.vault
                .inject(name, purpose, &url, call.request.headers_mut())?;
        }
        tokio::select! {
            biased;
            () = lease.revoked() => Err(Fault::revoked().into()),
            response = async {
                Ok::<_, Error>(dialer.client(&call.shape)?.execute(call.request).await?)
            } => response,
        }
    }

    /// Runs every check, and records the request or its refusal.
    async fn admit(&self, passage: Passage, source: Source) -> Result<Admitted, Error> {
        let subject = Subject::of(&passage);
        let judged = self.judge(passage, source).await;
        let (mut admitted, redactions) = match judged {
            Ok(judged) => judged,
            Err(error) => {
                self.refused(&subject, &error).await;
                return Err(error);
            }
        };
        let bytes = admitted.bytes();
        let event = EgressEvent {
            permit: Some(admitted.permit.id()),
            bytes,
            redactions,
            ..subject.event(self, EgressAction::Send, String::new())
        };
        self.record(event)
            .await
            .map_err(|refusal| subject.denied(refusal))?;
        admitted.held.add_bytes(bytes);
        admitted.call.shape.fixed_origin = true;
        if !admitted.lease.is_open() {
            return Err(Fault::revoked().into());
        }
        Ok(admitted)
    }

    async fn judge(&self, passage: Passage, source: Source) -> Result<(Admitted, usize), Error> {
        let subject = Subject::of(&passage);
        if self.desk.is_local_only() {
            return Err(subject.denied(Refusal::LocalOnly).into());
        }
        org::check(&passage.request, passage.shape.purpose)
            .map_err(|refusal| subject.denied(refusal))?;
        if passage.carried.stays_here() {
            return Err(subject.denied(Refusal::TaintedPrivate).into());
        }
        let Passage {
            shape,
            mut request,
            credential,
            permit,
            ..
        } = passage;
        let purpose = shape.purpose;
        let size = request
            .body()
            .and_then(reqwest::Body::as_bytes)
            .map_or(0, <[u8]>::len);
        let searched = if size > SEARCHED_IN_PLACE {
            let vault = Arc::clone(&self.vault);
            let search = move || {
                let found = inspect(&mut request, purpose, source, &vault);
                (request, found)
            };
            let done = tokio::task::spawn_blocking(search).await;
            let (searched, found) = done.map_err(|_| subject.denied(Refusal::Unscannable))?;
            request = searched;
            found
        } else {
            inspect(&mut request, purpose, source, &self.vault)
        };
        let redactions = searched.map_err(|refusal| subject.denied(refusal))?;
        let call = Call {
            shape,
            request,
            credential,
        };
        let scope = call.scope().map_err(Fault::from)?;
        // WHY: only a host of the user's own network takes a stream of unknown length.
        let body = call
            .body_bytes()
            .unwrap_or_else(|| Rule::of(purpose).max_body);
        let bytes = call.head_bytes().saturating_add(body);
        let permit = match permit {
            Some(permit) => permit,
            None => self
                .desk
                .issue(scope.clone(), bytes, MAX_PERMIT_TTL)
                .map_err(Fault::from)?,
        };
        let lease = self
            .desk
            .charge(&permit, &scope, bytes)
            .map_err(Fault::from)?;
        let held = self.open.enter(Disclosure {
            purpose: purpose.label(),
            origin: scope.origin().to_owned(),
            permit: permit.id(),
            bytes: 0,
        });
        let admitted = Admitted {
            call,
            permit,
            lease,
            held,
        };
        Ok((admitted, redactions))
    }

    /// Records a request that its client refused.
    pub(crate) async fn turn_away(&self, passage: &Passage, error: &Error) {
        self.refused(&Subject::of(passage), error).await;
    }

    /// Records that something did not leave.
    async fn refused(&self, subject: &Subject, error: &Error) {
        let event = subject.event(self, EgressAction::Refused, error.to_string());
        // WHY: nothing was sent, so a journal that fails lets nothing slip past.
        let _ = self.record(event).await;
    }

    /// Issues a permit for more bytes on a stream that is already open.
    fn extend(&self, scope: &EgressScope, bytes: u64) -> Result<EgressPermit, PermitRefusal> {
        let permit = self.desk.issue(scope.clone(), bytes, MAX_PERMIT_TTL)?;
        self.desk.charge(&permit, scope, bytes)?;
        Ok(permit)
    }
}

struct Admitted {
    call: Call,
    permit: EgressPermit,
    lease: Lease,
    held: Held,
}

impl Admitted {
    fn bytes(&self) -> u64 {
        let request = &self.call.request;
        let body = self
            .call
            .body_bytes()
            .unwrap_or_else(|| Rule::of(self.call.shape.purpose).max_body);
        head_bytes(request.method(), request.url(), request.headers()).saturating_add(body)
    }
}

/// What the journal calls a request.
struct Subject {
    purpose: HttpPurpose,
    method: Method,
    origin: String,
    host: String,
}

impl Subject {
    fn of(passage: &Passage) -> Self {
        let url = passage.request.url();
        Self {
            purpose: passage.shape.purpose,
            method: passage.request.method().clone(),
            origin: policy::origin(url),
            host: url.host_str().unwrap_or("no host").to_owned(),
        }
    }

    fn denied(&self, refusal: Refusal) -> EgressDenied {
        EgressDenied {
            purpose: self.purpose,
            host: self.host.clone(),
            refusal,
        }
    }

    fn event(&self, proxy: &OutboundProxy, action: EgressAction, detail: String) -> EgressEvent {
        EgressEvent {
            action,
            purpose: self.purpose.label(),
            origin: self.origin.clone(),
            method: self.method.to_string(),
            permit: None,
            policy_epoch: proxy.desk.policy_epoch(),
            bytes: 0,
            redactions: 0,
            detail,
        }
    }
}

fn stray(detail: &str) -> Fault {
    Fault::new(FaultKind::Redirect, detail)
}

/// Where a redirect points, or nothing for any other response.
fn target(response: &Response) -> Result<Option<Url>, Fault> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Ok(None);
    }
    let Some(location) = response.headers().get(LOCATION) else {
        return Ok(None);
    };
    let text = location
        .to_str()
        .map_err(|_| stray("the redirect has no valid address"))?;
    let mut url = response
        .url()
        .join(text)
        .map_err(|_| stray("the redirect has no valid address"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(stray("the redirect leaves the web"));
    }
    url.set_fragment(None);
    Ok(Some(url))
}

struct Current {
    proxy: Arc<OutboundProxy>,
    installed: bool,
}

static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

/// A proxy was installed before. It is not replaced, so that nothing can slip
/// past its journal and its permits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyInstalled;

impl fmt::Display for AlreadyInstalled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the outbound proxy is already installed")
    }
}

impl std::error::Error for AlreadyInstalled {}

/// Makes this the proxy of every client in the process, once.
///
/// Until then a proxy without a daemon and with a journal in memory is used.
/// Its connections are closed here and it sends nothing more.
pub fn install(proxy: Arc<OutboundProxy>) -> Result<(), AlreadyInstalled> {
    let mut current = lock(&CURRENT);
    if current.as_ref().is_some_and(|current| current.installed) {
        return Err(AlreadyInstalled);
    }
    let before = current.replace(Current {
        proxy,
        installed: true,
    });
    if let Some(before) = before {
        before.proxy.desk.apply(PolicyChange::LocalOnly(true));
        before.proxy.cut();
    }
    Ok(())
}

/// The installed proxy, or the one that serves until there is one.
pub(crate) fn current() -> Result<Arc<OutboundProxy>, Error> {
    let mut current = lock(&CURRENT);
    if let Some(current) = current.as_ref() {
        return Ok(Arc::clone(&current.proxy));
    }
    let desk =
        PermitDesk::new(0).map_err(|error| Fault::new(FaultKind::Program, error.to_string()))?;
    let proxy = Arc::new(OutboundProxy::direct(
        Arc::new(desk),
        Arc::default(),
        Arc::new(ChainJournal::default()),
    ));
    *current = Some(Current {
        proxy: Arc::clone(&proxy),
        installed: false,
    });
    Ok(proxy)
}

#[cfg(test)]
mod tests;
