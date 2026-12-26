//! Processes of native packs: started when needed, kept for a moment, never shared.
//!
//! A process serves one person in one workspace, with one version of the pack and one set of
//! rights. When any of these changes, the next run gets a new process.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::host::Host;
use lattice_plugin_api::manifest::{Manifest, Pool};
use lattice_plugin_api::types::{ErrorCode, Outcome, PackError, PackResult, Request};

use crate::child::Worker;
use crate::doors::Doors;
use crate::lock;
use crate::services::Caller;

const GIB: u64 = 1024 * 1024 * 1024;
const LOOK: Duration = Duration::from_millis(100);

/// What has to be equal for a process to be used again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkerKey {
    pub pack: String,
    /// The installed version.
    pub digest: Checksum,
    /// What the owner agreed to.
    pub rights: Checksum,
    pub policy_epoch: u64,
    pub caller: Caller,
    /// What this run needs from outside of the folders.
    pub doors: Doors,
}

/// One run of a native pack.
pub(crate) struct Job<'a> {
    pub key: WorkerKey,
    pub manifest: &'a Manifest,
    pub program: &'a Path,
    /// Folder with the files of the pack.
    pub bundle: &'a Path,
    pub request: Request,
    /// File behind each blob of the request.
    pub inputs: &'a [PathBuf],
    pub host: &'a dyn Host,
}

struct Idle {
    key: WorkerKey,
    worker: Worker,
    since: Instant,
}

#[derive(Default)]
struct Pools {
    idle: Vec<Idle>,
    busy: [usize; 2],
    reaping: bool,
    number: u64,
}

struct Shared {
    root: PathBuf,
    most: [usize; 2],
    keep: Duration,
    pools: Mutex<Pools>,
    freed: Condvar,
}

/// The processes of all native packs.
pub struct NativePacks(Arc<Shared>);

fn index(pool: Option<Pool>) -> usize {
    usize::from(pool == Some(Pool::Media))
}

/// How many data and media packs may run at once on a computer with this much memory.
pub fn places_for_memory(bytes: u64) -> [usize; 2] {
    match bytes / GIB {
        0..=11 => [1, 1],
        12..=23 => [2, 1],
        24..=47 => [4, 2],
        _ => [6, 3],
    }
}

struct Place<'a>(&'a Shared, usize);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        lock(&self.0.pools).busy[self.1] -= 1;
        self.0.freed.notify_all();
    }
}

impl NativePacks {
    /// `root` holds the folders of the processes and is emptied now.
    pub fn open(root: &Path, most: [usize; 2], keep: Duration) -> std::io::Result<Self> {
        if root.exists() {
            std::fs::remove_dir_all(root)?;
        }
        std::fs::create_dir_all(root)?;
        Ok(Self(Arc::new(Shared {
            root: root.canonicalize()?,
            most,
            keep,
            pools: Mutex::default(),
            freed: Condvar::new(),
        })))
    }

    /// Runs one action. `collect` gets the result and the work folder while the files are there.
    pub(crate) fn run<T>(
        &self,
        job: &Job<'_>,
        collect: impl FnOnce(Outcome, &Path) -> PackResult<T>,
    ) -> PackResult<T> {
        let place = self.place(index(job.manifest.pool), job.host)?;
        let mut worker = self.worker(job)?;
        let result = serve(&mut worker, job).and_then(|outcome| collect(outcome, &worker.work()));
        let inputs = worker.inputs();
        let emptied = std::fs::remove_dir_all(&inputs).and_then(|()| std::fs::create_dir(&inputs));
        if emptied.is_ok() && worker.is_ready() {
            self.keep(job.key.clone(), worker);
        }
        drop(place);
        result
    }

    fn place(&self, pool: usize, host: &dyn Host) -> PackResult<Place<'_>> {
        let mut pools = lock(&self.0.pools);
        while pools.busy[pool] >= self.0.most[pool] {
            if host.cancelled() {
                return Err(PackError::new(
                    ErrorCode::Cancelled,
                    "the run was cancelled",
                ));
            }
            pools = self
                .0
                .freed
                .wait_timeout(pools, LOOK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        pools.busy[pool] += 1;
        Ok(Place(&self.0, pool))
    }

    fn worker(&self, job: &Job<'_>) -> PackResult<Worker> {
        let mut old = Vec::new();
        let mut pools = lock(&self.0.pools);
        let mut found = None;
        for mut idle in std::mem::take(&mut pools.idle) {
            let replaced = idle.key.pack == job.key.pack && idle.key.caller == job.key.caller;
            if found.is_none() && idle.key == job.key && idle.worker.is_ready() {
                found = Some(idle.worker);
            } else if replaced && idle.key != job.key {
                old.push(idle);
            } else {
                pools.idle.push(idle);
            }
        }
        pools.number += 1;
        let folder = self.0.root.join(pools.number.to_string());
        drop(pools);
        drop(old);
        match found {
            Some(worker) => Ok(worker),
            None => Worker::start(
                job.manifest,
                job.program,
                job.bundle,
                &job.key.doors,
                folder,
            ),
        }
    }

    fn keep(&self, key: WorkerKey, worker: Worker) {
        let mut pools = lock(&self.0.pools);
        pools.idle.push(Idle {
            key,
            worker,
            since: Instant::now(),
        });
        if !pools.reaping {
            let shared = Arc::downgrade(&self.0);
            pools.reaping = std::thread::Builder::new()
                .name("pack-idle".into())
                .spawn(move || reap(&shared))
                .is_ok();
            if !pools.reaping {
                pools.idle.clear();
            }
        }
    }

    /// Ends idle processes of one pack, or of all packs.
    pub fn stop_idle(&self, pack: Option<&str>) {
        let mut pools = lock(&self.0.pools);
        let (gone, kept) = std::mem::take(&mut pools.idle)
            .into_iter()
            .partition(|idle| pack.is_none_or(|pack| idle.key.pack == pack));
        pools.idle = kept;
        drop(pools);
        drop::<Vec<Idle>>(gone);
    }

    /// Processes that wait for work.
    pub fn idle(&self) -> usize {
        lock(&self.0.pools).idle.len()
    }

    /// Processes that work.
    pub fn busy(&self) -> usize {
        lock(&self.0.pools).busy.iter().sum()
    }
}

impl Drop for NativePacks {
    fn drop(&mut self) {
        self.stop_idle(None);
    }
}

/// Ends processes that nobody used for a while, and itself after the last one.
fn reap(shared: &Weak<Shared>) {
    loop {
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let keep = shared.keep;
        let mut pools = lock(&shared.pools);
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut pools.idle)
            .into_iter()
            .partition(|idle| idle.since.elapsed() >= keep);
        pools.idle = kept;
        let last = pools.idle.is_empty();
        pools.reaping = !last;
        drop(pools);
        drop(gone);
        if last {
            return;
        }
        drop(shared);
        std::thread::sleep((keep / 10).clamp(Duration::from_millis(10), Duration::from_secs(1)));
    }
}

fn serve(worker: &mut Worker, job: &Job<'_>) -> PackResult<Outcome> {
    let folder = worker.inputs();
    let mut request = job.request.clone();
    for (index, (blob, source)) in request.blobs.iter_mut().zip(job.inputs).enumerate() {
        let ending = Path::new(&blob.name)
            .extension()
            .and_then(|ending| ending.to_str())
            .filter(|ending| ending.len() <= 12 && ending.chars().all(char::is_alphanumeric));
        let path = folder.join(match ending {
            Some(ending) => format!("{index}.{ending}"),
            None => index.to_string(),
        });
        std::fs::copy(source, &path).map_err(|error| PackError::internal(error.to_string()))?;
        blob.path = Some(path.to_string_lossy().into_owned());
    }
    worker.invoke(job.manifest, &request, job.host)
}
