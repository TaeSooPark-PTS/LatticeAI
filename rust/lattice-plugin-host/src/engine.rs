//! The engine with its fixed number of places, and the components that are ready to run.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use protocol::daemon::{Component as Source, MAX_COMPONENT_BYTES, MAX_INSTANCES};
use protocol::types::{ErrorCode, PackError, PackResult};
use sha2::{Digest, Sha256};
use wasmtime::component::Component;
use wasmtime::{Engine, InstanceAllocationStrategy, PoolingAllocationConfig};

use crate::bindings::PluginPre;
use crate::bridge::{
    base_config, prepare, Invocation, MAX_CORE_INSTANCES, MAX_CORE_MEMORIES, MAX_CORE_TABLES,
    MAX_TABLE_ELEMENTS,
};
use crate::cache::{hex, read_plain, Cache};

/// Address space of one memory. A manifest asks for less, and that is what it gets.
const MAX_MEMORY_BYTES: usize = 1024 * 1024 * 1024;

pub type Prepared = Arc<PluginPre<Invocation>>;

/// Makes the engine. All memory places are set apart here, so a run only fills one.
pub fn engine(max_instances: u32) -> wasmtime::Result<Engine> {
    let most = max_instances.clamp(1, MAX_INSTANCES);
    let each = |count: usize| {
        u32::try_from(count)
            .unwrap_or(u32::MAX)
            .saturating_mul(most)
    };
    let mut pool = PoolingAllocationConfig::default();
    pool.total_component_instances(most)
        .total_core_instances(each(MAX_CORE_INSTANCES))
        .total_memories(each(MAX_CORE_MEMORIES))
        .total_tables(each(MAX_CORE_TABLES))
        .max_core_instances_per_component(u32::try_from(MAX_CORE_INSTANCES)?)
        .max_memories_per_component(u32::try_from(MAX_CORE_MEMORIES)?)
        .max_tables_per_component(u32::try_from(MAX_CORE_TABLES)?)
        .table_elements(MAX_TABLE_ELEMENTS)
        .max_memory_size(MAX_MEMORY_BYTES)
        .max_unused_warm_slots(0);
    let mut config = base_config();
    config.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
    Engine::new(&config)
}

#[derive(Default)]
struct Slot {
    ready: Mutex<Option<Prepared>>,
}

/// Components by checksum. Two runs of the same one never compile it twice.
pub struct Components {
    engine: Engine,
    cache: Option<Cache>,
    slots: Mutex<HashMap<String, (Arc<Slot>, Instant)>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Components {
    /// Without a usable cache folder everything still runs, it only compiles more often.
    pub fn new(engine: Engine, folder: PathBuf, key: [u8; 32]) -> Self {
        let cache = Cache::open(folder, key, &engine).ok();
        Self {
            engine,
            cache,
            slots: Mutex::default(),
        }
    }

    /// Gives the component ready to run, from memory, from the cache or by compiling it.
    pub fn get(&self, source: &Source) -> PackResult<Prepared> {
        let slot = {
            let mut slots = lock(&self.slots);
            let (slot, used) = slots
                .entry(source.sha256.clone())
                .or_insert_with(|| (Arc::default(), Instant::now()));
            *used = Instant::now();
            Arc::clone(slot)
        };
        let mut ready = lock(&slot.ready);
        if let Some(prepared) = ready.as_ref() {
            return Ok(Arc::clone(prepared));
        }
        let prepared = Arc::new(self.load(source)?);
        *ready = Some(Arc::clone(&prepared));
        Ok(prepared)
    }

    fn load(&self, source: &Source) -> PackResult<PluginPre<Invocation>> {
        let broken = |error: wasmtime::Error| {
            PackError::new(
                ErrorCode::Unsupported,
                format!("not a usable component: {error:#}"),
            )
        };
        let cached = self
            .cache
            .as_ref()
            .and_then(|cache| cache.load(&self.engine, &source.sha256));
        if let Some(component) = cached {
            return prepare(&component).map_err(broken);
        }
        let bytes = read_plain(&source.path, MAX_COMPONENT_BYTES).map_err(|error| {
            PackError::new(
                ErrorCode::Unavailable,
                format!("cannot read the component: {error}"),
            )
        })?;
        if hex(&Sha256::digest(&bytes)) != source.sha256 {
            return Err(PackError::denied(
                "the component is not the one that was installed",
            ));
        }
        let component = Component::from_binary(&self.engine, &bytes).map_err(broken)?;
        let prepared = prepare(&component).map_err(broken)?;
        if let Some(cache) = &self.cache {
            cache
                .save(&source.sha256, &component)
                .unwrap_or_else(|error| eprintln!("cannot keep a compiled component: {error}"));
        }
        Ok(prepared)
    }

    /// Notes that a run of this component ended now.
    pub fn touch(&self, sha256: &str) {
        if let Some((_, used)) = lock(&self.slots).get_mut(sha256) {
            *used = Instant::now();
        }
    }

    /// Forgets components that nobody uses. Answers when the next one is due.
    pub fn forget_idle(&self, idle: Duration) -> Option<Duration> {
        let mut slots = lock(&self.slots);
        slots.retain(|_, (slot, used)| Arc::strong_count(slot) > 1 || used.elapsed() < idle);
        slots
            .values()
            .map(|(_, used)| idle.saturating_sub(used.elapsed()))
            .min()
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }
}
