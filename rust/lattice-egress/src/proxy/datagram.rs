//! Datagrams between paired devices.
//!
//! QUIC needs UDP, which `lattice-egressd` does not carry, so this socket belongs to the process
//! itself. It still passes the same steps as every other connection: the static rule of
//! [`HttpPurpose::PairedDevice`] keeps it on this machine and the local network, a permit is
//! charged and a record is stored before the first byte of each block goes to an address, and a
//! withdrawal of permits closes it for good. What it carries is encrypted by QUIC, so it is not
//! searched for secrets.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use lattice_base::resource::tasks;
use lattice_base::resource::WorkClass;
use lattice_base::runtime::lock;
use reqwest::{Method, Url};
use tokio::io::ReadBuf;
use tokio::net::UdpSocket;

use super::open::{Cut, Held};
use super::{Disclosure, EgressAction, EgressEvent, OutboundProxy};
use crate::client::offline;
use crate::fault::Fault;
use crate::http_client::HttpPurpose;
use crate::permit::{EgressScope, PermitRefusal};
use crate::policy::{self, Outgoing, Reach, Refusal};

/// What one permit lets this machine send to one address.
const BLOCK: u64 = 1024 * 1024;
const BLOCK_LIFE: Duration = Duration::from_secs(25);
/// How long an address stays refused before it may be asked for again.
const REFUSED_LIFE: Duration = Duration::from_secs(5);
/// More strangers than this at once are not answered.
const MAX_HEARD: usize = 128;
const PURPOSE: HttpPurpose = HttpPurpose::PairedDevice;

#[derive(Debug, Clone, Copy)]
enum Account {
    /// The permit and the record of the next block are on their way.
    Paying,
    Paid {
        left: u64,
        since: Instant,
    },
    Refused {
        since: Instant,
    },
}

#[derive(Debug, Default)]
struct State {
    cut: bool,
    /// Addresses of paired devices that this machine may address first.
    approved: HashSet<SocketAddr>,
    /// Addresses that sent something here and may be answered.
    heard: HashMap<SocketAddr, Instant>,
    accounts: HashMap<SocketAddr, Account>,
    paying: usize,
    writers: Vec<Waker>,
    reader: Option<Waker>,
}

#[derive(Debug, Default)]
struct Shared(Mutex<State>);

impl Shared {
    fn wake_writers(&self) {
        let writers = std::mem::take(&mut lock(&self.0).writers);
        writers.into_iter().for_each(Waker::wake);
    }

    fn settle(&self, to: SocketAddr, paid: bool) {
        {
            let mut state = lock(&self.0);
            state.paying = state.paying.saturating_sub(1);
            let since = Instant::now();
            let account = if paid {
                Account::Paid { left: BLOCK, since }
            } else {
                Account::Refused { since }
            };
            state.accounts.insert(to, account);
        }
        self.wake_writers();
    }
}

impl Cut for Shared {
    fn cut(&self) {
        let reader = {
            let mut state = lock(&self.0);
            state.cut = true;
            state.accounts.clear();
            state.approved.clear();
            state.heard.clear();
            state.reader.take()
        };
        if let Some(reader) = reader {
            reader.wake();
        }
        self.wake_writers();
    }
}

/// A UDP socket that only reaches devices on this machine and the local network.
pub struct PairedSocket {
    socket: UdpSocket,
    shared: Arc<Shared>,
    proxy: Arc<OutboundProxy>,
    held: Arc<Held>,
}

impl fmt::Debug for PairedSocket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairedSocket")
            .field("address", &self.socket.local_addr().ok())
            .finish_non_exhaustive()
    }
}

fn refused(refusal: impl fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, refusal.to_string())
}

impl PairedSocket {
    /// Opens the socket on the installed proxy. Nothing is opened while this machine is offline.
    pub fn open(bind: SocketAddr) -> io::Result<Self> {
        let proxy = super::current().map_err(io::Error::other)?;
        Self::open_on(bind, proxy)
    }

    /// The same, on this proxy instead of the installed one.
    pub fn open_on(bind: SocketAddr, proxy: Arc<OutboundProxy>) -> io::Result<Self> {
        let limits = lattice_base::runtime::org_limits::current();
        if offline() || proxy.desk.is_local_only() || !limits.outside_network {
            return Err(refused(PermitRefusal::LocalOnly));
        }
        let bindable =
            bind.ip().is_unspecified() || Reach::of_address(bind.ip()) != Reach::Internet;
        if !bindable {
            return Err(refused("the address is not on the local network"));
        }
        let shared = Arc::new(Shared::default());
        let held = proxy.open.enter(Disclosure {
            purpose: PURPOSE.label(),
            origin: String::new(),
            permit: 0,
            bytes: 0,
        });
        held.guard(Arc::<Shared>::clone(&shared));
        let socket = std::net::UdpSocket::bind(bind)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket: UdpSocket::from_std(socket)?,
            shared,
            proxy,
            held: Arc::new(held),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Whether permits were withdrawn. A closed socket never opens again.
    pub fn is_closed(&self) -> bool {
        lock(&self.shared.0).cut
    }

    /// Lets this machine send to the address of a paired device before it was heard from.
    pub fn approve(&self, to: SocketAddr) -> io::Result<()> {
        judge(to)?;
        let mut state = lock(&self.shared.0);
        if state.cut {
            return Err(refused(Fault::revoked()));
        }
        state.approved.insert(to);
        Ok(())
    }

    /// Takes the approval back. What was paid for the address is lost.
    pub fn forget(&self, to: SocketAddr) {
        let mut state = lock(&self.shared.0);
        state.approved.remove(&to);
        state.heard.remove(&to);
        if !matches!(state.accounts.get(&to), Some(Account::Paying)) {
            state.accounts.remove(&to);
        }
    }

    /// Sends one datagram, or tells to wait until its block is recorded.
    ///
    /// A datagram to an address that may not be reached is dropped, as a network would do.
    pub fn try_send(&self, bytes: &[u8], to: SocketAddr) -> io::Result<()> {
        let size = bytes.len() as u64;
        {
            let mut state = lock(&self.shared.0);
            if state.cut {
                return Err(refused(Fault::revoked()));
            }
            if !state.approved.contains(&to) && !state.heard.contains_key(&to) {
                return Ok(());
            }
            match state.accounts.get_mut(&to) {
                Some(Account::Paid { left, since })
                    if *left >= size && since.elapsed() <= BLOCK_LIFE =>
                {
                    self.socket.try_send_to(bytes, to)?;
                    *left -= size;
                    drop(state);
                    self.held.add_bytes(size);
                    return Ok(());
                }
                Some(Account::Paying) => return Err(io::ErrorKind::WouldBlock.into()),
                Some(Account::Refused { since }) if since.elapsed() <= REFUSED_LIFE => {
                    return Ok(());
                }
                _ => {}
            }
            state
                .accounts
                .retain(|_, account| !matches!(account, Account::Paid { since, .. } | Account::Refused { since } if since.elapsed() > BLOCK_LIFE));
            state.accounts.insert(to, Account::Paying);
            state.paying += 1;
        }
        self.pay(to);
        Err(io::ErrorKind::WouldBlock.into())
    }

    fn pay(&self, to: SocketAddr) {
        let (proxy, shared) = (Arc::clone(&self.proxy), Arc::clone(&self.shared));
        tasks::spawn("paired-device-record", WorkClass::Interactive, async move {
            let paid = proxy.pay_for_datagrams(to).await;
            shared.settle(to, paid);
        });
    }

    /// Ready when a datagram that had to wait may be tried again.
    pub fn poll_writable(&self, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        {
            let mut state = lock(&self.shared.0);
            if state.cut {
                return Poll::Ready(Err(refused(Fault::revoked())));
            }
            if state.paying > 0 {
                state.writers.push(context.waker().clone());
                return Poll::Pending;
            }
        }
        self.socket.poll_send_ready(context)
    }

    /// Receives one datagram. What comes from beyond the local network is not even looked at.
    pub fn poll_recv(
        &self,
        context: &mut Context<'_>,
        buffer: &mut [u8],
    ) -> Poll<io::Result<(usize, SocketAddr)>> {
        loop {
            {
                let mut state = lock(&self.shared.0);
                if state.cut {
                    return Poll::Ready(Err(refused(Fault::revoked())));
                }
                state.reader = Some(context.waker().clone());
            }
            let mut read = ReadBuf::new(buffer);
            let from = match self.socket.poll_recv_from(context, &mut read) {
                Poll::Pending => return Poll::Pending,
                // WHY: Windows and Linux report a peer that went away on the next read.
                Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::ConnectionReset => {
                    continue;
                }
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Ready(Ok(from)) => from,
            };
            let size = read.filled().len();
            if judge(from).is_ok() && self.hear(from) {
                return Poll::Ready(Ok((size, from)));
            }
        }
    }

    fn hear(&self, from: SocketAddr) -> bool {
        let mut state = lock(&self.shared.0);
        let now = Instant::now();
        if state.approved.contains(&from) {
            return true;
        }
        if state.heard.len() >= MAX_HEARD && !state.heard.contains_key(&from) {
            state
                .heard
                .retain(|_, last| now.duration_since(*last) <= BLOCK_LIFE);
            if state.heard.len() >= MAX_HEARD {
                return false;
            }
        }
        state.heard.insert(from, now);
        true
    }
}

fn address_url(to: SocketAddr) -> io::Result<Url> {
    Url::parse(&format!("https://{to}")).map_err(io::Error::other)
}

/// Judges an address by the static rule of the purpose.
fn judge(to: SocketAddr) -> io::Result<Url> {
    let url = address_url(to)?;
    let outgoing = Outgoing {
        purpose: PURPOSE,
        method: &Method::POST,
        url: &url,
        body_bytes: Some(BLOCK),
    };
    policy::check(outgoing, &[], false).map_err(refused)?;
    Ok(url)
}

impl OutboundProxy {
    /// Charges and records the next block to one address. Nothing may be sent when this is false.
    async fn pay_for_datagrams(&self, to: SocketAddr) -> bool {
        let Some(scope) = judge(to)
            .ok()
            .and_then(|url| EgressScope::of(PURPOSE, &url))
        else {
            return false;
        };
        let event = |action, permit, bytes, detail| EgressEvent {
            action,
            purpose: PURPOSE.label(),
            origin: scope.origin().to_owned(),
            method: "QUIC".to_owned(),
            permit,
            policy_epoch: self.desk.policy_epoch(),
            bytes,
            redactions: 0,
            detail,
        };
        let permit = match self.extend(&scope, BLOCK) {
            Ok(permit) => permit,
            Err(refusal) => {
                let refusal = event(EgressAction::Refused, None, 0, refusal.to_string());
                // WHY: nothing was sent, so a journal that fails lets nothing slip past.
                let _ = self.record(refusal).await;
                return false;
            }
        };
        let detail = "up to this much".to_owned();
        let sending = event(EgressAction::Send, Some(permit.id()), BLOCK, detail);
        let kept: Result<(), Refusal> = self.record(sending).await;
        kept.is_ok()
    }
}
