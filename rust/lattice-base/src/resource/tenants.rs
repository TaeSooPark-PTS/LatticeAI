//! Shares this machine between the tenants of an organization.
//!
//! The next grant goes to the tenant whose dominant share is smallest for its weight: the largest
//! part it holds of any one resource. A request that is next in turn and does not fit yet keeps
//! its turn, so smaller ones cannot pass it for ever, and a tenant that reached its own limit
//! holds up nobody else.
//!
//! Without a policy that names tenants, everything is granted at once.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use tokio::sync::oneshot;

use crate::runtime::lock;

/// How many requests of one tenant may wait.
const MOST_WAITING: usize = 256;
/// Answers a model server gives at once unless it is told otherwise.
const DEFAULT_GENERATIONS: u64 = 4;
/// Set to the number of answers that the models of this machine give at once.
pub const GENERATIONS_ENV: &str = "LATTICEAI_GENERATIONS_AT_ONCE";
/// What the model keeps in memory for each token of an answer and its prompt.
pub const BYTES_PER_TOKEN: u64 = 256 * 1024;

/// The action named when a tenant's work is turned away.
pub const DENIED: &str = "tenant_share";

/// What one piece of work holds while it runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Amount {
    pub requests: u64,
    pub memory: u64,
    pub gpu: u64,
}

impl Amount {
    pub const ONE_REQUEST: Self = Self {
        requests: 1,
        memory: 0,
        gpu: 0,
    };

    fn parts(self) -> [u64; 3] {
        [self.requests, self.memory, self.gpu]
    }

    fn each(self, other: Self, with: impl Fn(u64, u64) -> u64) -> Self {
        Self {
            requests: with(self.requests, other.requests),
            memory: with(self.memory, other.memory),
            gpu: with(self.gpu, other.gpu),
        }
    }

    fn fits(self, limit: Self) -> bool {
        let mut pairs = self.parts().into_iter().zip(limit.parts());
        pairs.all(|(wanted, limit)| wanted <= limit)
    }

    /// The largest part that this is of any one resource.
    fn dominant(self, capacity: Self) -> f64 {
        let pairs = self.parts().into_iter().zip(capacity.parts());
        pairs
            .filter(|(_, whole)| *whole > 0)
            .map(|(part, whole)| part as f64 / whole as f64)
            .fold(0.0, f64::max)
    }
}

/// The most a tenant may hold at once, and how much its turn counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quota {
    pub most: Amount,
    pub weight: u32,
}

const OPEN: Quota = Quota {
    most: Amount {
        requests: u64::MAX,
        memory: u64::MAX,
        gpu: u64::MAX,
    },
    weight: 1,
};

impl Default for Quota {
    fn default() -> Self {
        OPEN
    }
}

/// Why work was turned away instead of waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It would never fit into what the tenant may hold.
    TooLarge {
        what: &'static str,
        limit: u64,
        wanted: u64,
    },
    /// Too many requests of the tenant wait already.
    Busy,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge {
                what,
                limit,
                wanted,
            } => write!(
                formatter,
                "this needs {wanted} {what}, and your organization gives your team {limit}"
            ),
            Self::Busy => formatter.write_str("too many requests of your team are waiting"),
        }
    }
}

impl std::error::Error for Refusal {}

struct Waiting {
    id: u64,
    wants: Amount,
    tell: oneshot::Sender<Result<Grant, Refusal>>,
}

#[derive(Default)]
struct Account {
    held: Amount,
    line: VecDeque<Waiting>,
    clock: f64,
}

struct Book {
    capacity: Amount,
    quotas: Option<BTreeMap<String, Quota>>,
    accounts: BTreeMap<String, Account>,
    in_use: Amount,
    now: f64,
    next_id: u64,
}

impl Book {
    fn quota(&self, tenant: &str) -> Quota {
        let quotas = self.quotas.as_ref();
        quotas
            .and_then(|quotas| quotas.get(tenant).copied())
            .unwrap_or_default()
    }

    fn too_large(&self, tenant: &str, wants: Amount) -> Option<Refusal> {
        self.quotas.as_ref()?;
        let most = self.quota(tenant).most;
        let names = ["answers at once", "bytes of memory", "bytes of GPU memory"];
        let parts = wants.parts().into_iter().zip(most.parts());
        names
            .into_iter()
            .zip(parts)
            .find(|(_, (wanted, limit))| wanted > limit)
            .map(|(what, (wanted, limit))| Refusal::TooLarge {
                what,
                limit,
                wanted,
            })
    }

    /// What the work will hold. It never counts as more than the whole machine, so that it can
    /// still run alone.
    fn admit(&self, tenant: &str, wants: Amount) -> Result<Amount, Refusal> {
        if self.quotas.is_none() {
            return Ok(wants);
        }
        if let Some(why) = self.too_large(tenant, wants) {
            return Err(why);
        }
        let account = self.accounts.get(tenant);
        if account.is_some_and(|account| account.line.len() >= MOST_WAITING) {
            return Err(Refusal::Busy);
        }
        Ok(wants.each(self.capacity, u64::min))
    }

    fn drop_what_never_fits(&mut self) -> Vec<(Waiting, Refusal)> {
        let mut lines: Vec<(String, VecDeque<Waiting>)> = Vec::new();
        for (tenant, account) in &mut self.accounts {
            lines.push((tenant.clone(), std::mem::take(&mut account.line)));
        }
        let mut refused = Vec::new();
        for (tenant, line) in lines {
            let mut kept = VecDeque::new();
            for waiting in line {
                match self.too_large(&tenant, waiting.wants) {
                    Some(why) => refused.push((waiting, why)),
                    None => kept.push_back(waiting),
                }
            }
            if let Some(account) = self.accounts.get_mut(&tenant) {
                account.line = kept;
            }
        }
        refused
    }

    /// The tenant whose turn it is, among those that may hold more.
    fn next_tenant(&self) -> Option<String> {
        let ready = self.accounts.iter().filter_map(|(tenant, account)| {
            let wants = account.line.front()?.wants;
            let quota = self.quota(tenant);
            let after = account.held.each(wants, u64::saturating_add);
            let share = account.held.dominant(self.capacity) / f64::from(quota.weight.max(1));
            (self.quotas.is_none() || after.fits(quota.most)).then_some((
                share,
                account.clock,
                tenant,
            ))
        });
        ready
            .min_by(|left, right| {
                left.0
                    .total_cmp(&right.0)
                    .then(left.1.total_cmp(&right.1))
                    .then(left.2.cmp(right.2))
            })
            .map(|(_, _, tenant)| tenant.clone())
    }

    fn grant_next(&mut self) -> Option<(String, Waiting)> {
        let tenant = self.next_tenant()?;
        let weight = f64::from(self.quota(&tenant).weight.max(1));
        let open = self.quotas.is_none();
        let account = self.accounts.get_mut(&tenant)?;
        let wants = account.line.front()?.wants;
        let after = self.in_use.each(wants, u64::saturating_add);
        if !open && !after.fits(self.capacity) {
            return None;
        }
        let waiting = account.line.pop_front()?;
        account.held = account.held.each(wants, u64::saturating_add);
        self.now = self.now.max(account.clock);
        account.clock = self.now + wants.dominant(self.capacity) / weight;
        self.in_use = after;
        Some((tenant, waiting))
    }

    fn release(&mut self, tenant: &str, held: Amount) {
        self.in_use = self.in_use.each(held, u64::saturating_sub);
        if let Some(account) = self.accounts.get_mut(tenant) {
            account.held = account.held.each(held, u64::saturating_sub);
        }
        self.forget_idle();
    }

    /// Drops what no later turn depends on.
    fn forget_idle(&mut self) {
        let now = self.now;
        let quiet = self.in_use == Amount::default()
            && self
                .accounts
                .values()
                .all(|account| account.line.is_empty());
        self.accounts.retain(|_, account| {
            !account.line.is_empty()
                || account.held != Amount::default()
                || (!quiet && account.clock > now)
        });
    }
}

/// How much one tenant holds and how much of its work waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TenantUse {
    /// Empty for work of people who belong to no tenant.
    pub tenant: String,
    pub held: Amount,
    pub waiting: usize,
}

/// Something that tenants take turns at.
#[derive(Clone)]
pub struct FairShare(Arc<Mutex<Book>>);

impl std::fmt::Debug for FairShare {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("FairShare")
            .field(&self.usage())
            .finish()
    }
}

impl FairShare {
    pub fn new(capacity: Amount) -> Self {
        Self(Arc::new(Mutex::new(Book {
            capacity,
            quotas: None,
            accounts: BTreeMap::new(),
            in_use: Amount::default(),
            now: 0.0,
            next_id: 0,
        })))
    }

    /// Puts the quotas of a policy in force, or none. Work that runs already keeps what it holds.
    pub fn enforce(&self, quotas: Option<BTreeMap<String, Quota>>) {
        let refused = {
            let mut book = lock(&self.0);
            book.quotas = quotas;
            book.drop_what_never_fits()
        };
        for (waiting, why) in refused {
            let unheard = waiting.tell.send(Err(why));
            drop(unheard);
        }
        self.serve();
    }

    /// Waits for the turn of `tenant`. An empty name stands for everybody without a tenant.
    ///
    /// Dropping the future gives the place in the line back.
    pub async fn acquire(&self, tenant: &str, wants: Amount) -> Result<Grant, Refusal> {
        let (tell, told) = oneshot::channel();
        let place = {
            let mut book = lock(&self.0);
            let wants = book.admit(tenant, wants)?;
            book.next_id += 1;
            let id = book.next_id;
            let account = book.accounts.entry(tenant.to_owned()).or_default();
            account.line.push_back(Waiting { id, wants, tell });
            Place {
                share: self,
                tenant,
                id,
            }
        };
        self.serve();
        let granted = told.await.unwrap_or(Err(Refusal::Busy));
        drop(place);
        granted
    }

    fn serve(&self) {
        loop {
            let Some((tenant, waiting)) = lock(&self.0).grant_next() else {
                return;
            };
            let grant = Grant {
                share: self.clone(),
                tenant,
                held: waiting.wants,
            };
            let unheard = waiting.tell.send(Ok(grant));
            drop(unheard);
        }
    }

    pub fn usage(&self) -> Vec<TenantUse> {
        let book = lock(&self.0);
        let accounts = book.accounts.iter();
        accounts
            .map(|(tenant, account)| TenantUse {
                tenant: tenant.clone(),
                held: account.held,
                waiting: account.line.len(),
            })
            .collect()
    }

    pub fn capacity(&self) -> Amount {
        lock(&self.0).capacity
    }
}

struct Place<'a> {
    share: &'a FairShare,
    tenant: &'a str,
    id: u64,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut book = lock(&self.share.0);
        let Some(account) = book.accounts.get_mut(self.tenant) else {
            return;
        };
        let before = account.line.len();
        account.line.retain(|waiting| waiting.id != self.id);
        if account.line.len() == before {
            return;
        }
        book.forget_idle();
        drop(book);
        self.share.serve();
    }
}

/// The right to run one piece of work. Dropping it gives the resources back.
#[derive(Debug)]
pub struct Grant {
    share: FairShare,
    tenant: String,
    held: Amount,
}

impl Grant {
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        lock(&self.share.0).release(&self.tenant, self.held);
        self.share.serve();
    }
}

/// Finds the tenant of a person.
type Directory = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

static DIRECTORY: Mutex<Option<Directory>> = Mutex::new(None);
static GENERATIONS: OnceLock<FairShare> = OnceLock::new();

/// Says how the tenant of a person is looked up in this process.
pub fn look_up_with(directory: impl Fn(&str) -> Option<String> + Send + Sync + 'static) {
    *lock(&DIRECTORY) = Some(Arc::new(directory));
}

/// The tenant of `person`, or an empty name for somebody who belongs to none.
pub fn tenant_of(person: &str) -> String {
    let directory = lock(&DIRECTORY).clone();
    directory
        .and_then(|directory| directory(person))
        .unwrap_or_default()
}

fn number_from(name: &str) -> Option<u64> {
    let set = std::env::var(name).ok()?;
    set.trim().parse().ok().filter(|number| *number > 0)
}

/// The turns at the models of this process.
pub fn generations() -> &'static FairShare {
    GENERATIONS.get_or_init(|| {
        let memory = super::MemoryBudgetPlan::from_host().model_budget_bytes;
        FairShare::new(Amount {
            requests: number_from(GENERATIONS_ENV).unwrap_or(DEFAULT_GENERATIONS),
            memory,
            gpu: gpu_bytes(memory),
        })
    })
}

fn gpu_bytes(memory: u64) -> u64 {
    let facts = lattice_sys::memory();
    if facts.unified {
        return facts.gpu_working_set_limit.unwrap_or(memory).min(memory);
    }
    let devices = lattice_sys::detect().gpus;
    let dedicated = devices.iter().filter_map(|device| device.dedicated_bytes);
    dedicated.sum()
}

fn answer_amount(context_bytes: u64) -> Amount {
    let has_gpu = generations().capacity().gpu > 0;
    let in_memory = !has_gpu || lattice_sys::memory().unified;
    Amount {
        requests: 1,
        memory: if in_memory { context_bytes } else { 0 },
        gpu: if has_gpu { context_bytes } else { 0 },
    }
}

tokio::task_local! {
    static TENANT: String;
    static HOLDS_A_TURN: ();
}

/// Runs work that names nobody itself for the tenant of `person`.
pub async fn on_behalf_of<T>(person: Option<&str>, work: impl Future<Output = T>) -> T {
    let tenant = match person.filter(|_| is_enforced()) {
        Some(person) => tenant_of(person),
        None => String::new(),
    };
    TENANT.scope(tenant, work).await
}

/// Waits until the tenant of `person` may have a model answer. Without a person, the tenant that
/// [`on_behalf_of`] named counts.
///
/// Gives `None` when no policy shares this machine, and when the work is part of an answer that
/// has its turn already.
pub async fn turn_at_the_model(
    person: Option<&str>,
    context_bytes: u64,
) -> Result<Option<Grant>, Refusal> {
    if !is_enforced() || HOLDS_A_TURN.try_with(|_| ()).is_ok() {
        return Ok(None);
    }
    let tenant = match person {
        Some(person) => tenant_of(person),
        None => TENANT.try_with(Clone::clone).unwrap_or_default(),
    };
    let wants = answer_amount(context_bytes);
    generations().acquire(&tenant, wants).await.map(Some)
}

/// Runs work that has its turn, so that no part of it waits for a second one.
pub async fn within_a_turn<T>(work: impl Future<Output = T>) -> T {
    HOLDS_A_TURN.scope((), work).await
}

/// Puts the tenants of the organization's policy in force. An empty map ends the sharing.
pub fn enforce(quotas: BTreeMap<String, Quota>) {
    if quotas.is_empty() && GENERATIONS.get().is_none() {
        return;
    }
    generations().enforce((!quotas.is_empty()).then_some(quotas));
}

/// Whether a policy shares this machine between tenants.
pub fn is_enforced() -> bool {
    let share = GENERATIONS.get();
    share.is_some_and(|share| lock(&share.0).quotas.is_some())
}

#[cfg(test)]
mod tests;
