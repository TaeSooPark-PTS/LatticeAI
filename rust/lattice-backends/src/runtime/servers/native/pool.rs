//! The sequences of the native engine as slots that later requests with the same scope continue.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use lattice_base::resource::kv::{EngineIdentity, PrefixKey, SlotState, SlotTable};
use lattice_base::runtime::{epoch::ScopedKey, lock};
use lattice_harness_api::HarnessResult;
use lattice_ipc_proto::engine::EngineCommand as Cmd;
use tokio::sync::{mpsc, Notify};

use super::sequence::Sequence;
use super::{ipc, Limits, NativeEngine, Responder};

/// Up to this many tokens are sooner read again than kept by copying the whole slot.
const CHEAP_TOKENS: usize = 512;

/// Whether prompts continued from a copy were seen to answer like prompts read from the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Trust {
    Unproven,
    Checking,
    Proven,
    Disabled,
}

#[derive(Debug)]
pub(super) struct Pool {
    pub table: Mutex<SlotTable>,
    pub freed: Notify,
    identity: EngineIdentity,
    /// Set for models that can't take tokens back, whose slots only ever grow.
    append_only: AtomicBool,
    checkpoints: usize,
    trust: AtomicU8,
}

/// Prompt starts worth keeping aside on a machine with this much memory.
fn checkpoint_limit(ram_gb: f64) -> usize {
    match ram_gb {
        ram if ram <= 16.0 => 0,
        ram if ram <= 32.0 => 1,
        ram if ram <= 48.0 => 2,
        _ => 4,
    }
}

fn identity(model: &std::path::Path) -> EngineIdentity {
    let written = std::fs::metadata(model).ok().map(|facts| {
        let changed = facts
            .modified()
            .ok()
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
        (facts.len(), changed.map(|at| at.as_nanos()))
    });
    let model = format!("{}:{written:?}", model.display());
    EngineIdentity::new(&model, &model, "chatml", "f16")
}

impl Pool {
    pub fn new(limits: Limits, model: &std::path::Path, swa_window: u32, ram_gb: f64) -> Self {
        let slots = limits.slots as usize;
        Self {
            table: Mutex::new(SlotTable::new(slots)),
            freed: Notify::new(),
            identity: identity(model),
            append_only: AtomicBool::new(swa_window > 0),
            checkpoints: checkpoint_limit(ram_gb).min(slots.saturating_sub(1)),
            trust: AtomicU8::new(Trust::Unproven as u8),
        }
    }

    pub fn key(&self, cache_key: &str) -> Option<PrefixKey> {
        let scope = ScopedKey::parse(cache_key)?;
        let key = PrefixKey {
            engine: self.identity,
            scope,
        };
        key.is_current().then_some(key)
    }

    pub fn append_only(&self) -> bool {
        self.append_only.load(Ordering::Acquire)
    }

    pub fn never_rewinds(&self) {
        self.append_only.store(true, Ordering::Release);
    }

    pub fn trust(&self) -> Trust {
        [
            Trust::Unproven,
            Trust::Checking,
            Trust::Proven,
            Trust::Disabled,
        ]
        .into_iter()
        .find(|trust| *trust as u8 == self.trust.load(Ordering::Acquire))
        .unwrap_or(Trust::Disabled)
    }

    /// Moves on from `from`, unless somebody else already did.
    pub fn judge(&self, from: Trust, to: Trust) -> bool {
        self.trust
            .compare_exchange(from as u8, to as u8, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Whether a prompt may start from a checkpoint.
    pub fn checkpoints_hold(&self) -> bool {
        !self.append_only() || self.trust() == Trust::Proven
    }

    /// Whether another checkpoint may be put aside.
    pub fn wants_checkpoint(&self) -> bool {
        (!self.append_only() || self.trust() != Trust::Disabled)
            && lock(&self.table).checkpoints() < self.checkpoints
    }

    pub fn free(&self, slot: usize, deleted: bool) {
        let next = if deleted {
            SlotState::Vacant
        } else {
            SlotState::Quarantined
        };
        lock(&self.table).advance(slot, next);
        self.freed.notify_waiters();
    }
}

/// A slot reserved for a sequence the engine hasn't made yet.
pub(super) struct Lease {
    pub engine: NativeEngine,
    pub slot: usize,
    pub taken: bool,
}

impl Lease {
    pub fn hold(mut self, id: u64) -> Held {
        self.taken = true;
        lock(&self.engine.pool.table).advance(self.slot, SlotState::Ready);
        Held {
            engine: self.engine.clone(),
            slot: self.slot,
            id,
            parked: false,
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.taken {
            self.engine.pool.free(self.slot, true);
        }
    }
}

/// A sequence of the engine that nobody else uses. Deleted when dropped, unless it was parked.
pub(super) struct Held {
    pub engine: NativeEngine,
    pub slot: usize,
    pub id: u64,
    pub parked: bool,
}

impl Held {
    pub fn enter(&self, state: SlotState) {
        lock(&self.engine.pool.table).advance(self.slot, state);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.parked {
            let mut table = lock(&self.engine.pool.table);
            self.engine.dismiss(&mut table, self.slot, self.id);
        }
    }
}

/// How a prompt gets its sequence.
pub(super) enum Plan {
    /// Go on in a sequence that holds the first `shared` tokens.
    Continue {
        source: Sequence,
        shared: usize,
    },
    /// Go on in a copy of it, leaving it as it is.
    Copy {
        source: Sequence,
        shared: usize,
        lease: Lease,
    },
    Create(Lease),
    /// Every slot is busy or being cleared.
    Wait,
}

impl NativeEngine {
    /// Has the engine drop a sequence. Its slot is vacant once the engine confirms.
    pub(super) fn dismiss(&self, table: &mut SlotTable, slot: usize, id: u64) {
        if !table.advance(slot, SlotState::Evicting) {
            return;
        }
        let delete = (
            Cmd::DeleteSeq { seq_id: id },
            Responder::Cleanup(Arc::clone(&self.pool), slot),
        );
        if let Err(mpsc::error::TrySendError::Full(cmd)) = self.requests.try_send(delete) {
            let tx = self.requests.clone();
            lattice_base::resource::tasks::spawn(
                "engine.delete",
                lattice_base::resource::WorkClass::Background,
                async move {
                    let _ = tx.send(cmd).await;
                },
            );
        }
    }

    pub(super) fn lease(&self, table: &mut SlotTable) -> Option<Lease> {
        table.reserve().map(|slot| Lease {
            engine: self.clone(),
            slot,
            taken: false,
        })
    }

    /// Drops every idle sequence whose scope was withdrawn.
    fn sweep(&self, table: &mut SlotTable) {
        for (slot, id) in table.sweep() {
            self.dismiss(table, slot, id);
        }
    }

    pub(super) fn plan(&self, tokens: &[u32], key: Option<&PrefixKey>) -> HarnessResult<Plan> {
        let mut table = lock(&self.pool.table);
        self.sweep(&mut table);
        if let Some(plan) = key.and_then(|key| self.reuse(&mut table, tokens, key)) {
            return Ok(plan);
        }
        if let Some(lease) = self.lease(&mut table) {
            return Ok(Plan::Create(lease));
        }
        if table.count(SlotState::Quarantined) == self.limits.slots as usize {
            return Err(ipc("engine has no usable sequence slot"));
        }
        if table.count(SlotState::Evicting) == 0 {
            if let Some((slot, id)) = table.least_needed(None) {
                self.dismiss(&mut table, slot, id);
            }
        }
        Ok(Plan::Wait)
    }

    fn reuse(&self, table: &mut SlotTable, tokens: &[u32], key: &PrefixKey) -> Option<Plan> {
        let reuse = table.best(
            key,
            tokens,
            !self.pool.append_only(),
            self.pool.checkpoints_hold(),
        )?;
        if reuse.checkpoint && table.count(SlotState::Vacant) == 0 {
            if table.count(SlotState::Evicting) > 0 {
                return Some(Plan::Wait);
            }
            if let Some((slot, id)) = table.least_needed(Some(reuse.slot)) {
                self.dismiss(table, slot, id);
                return Some(Plan::Wait);
            }
        }
        let held = table.claim(reuse.slot, key)?;
        let copies = reuse.checkpoint || held.len() - reuse.shared > CHEAP_TOKENS;
        let lease = copies.then(|| self.lease(table)).flatten();
        let mut source = Sequence::new(
            Held {
                engine: self.clone(),
                slot: reuse.slot,
                id: reuse.sequence,
                parked: false,
            },
            held,
            Some(key.clone()),
        );
        source.checkpoint = reuse.checkpoint && lease.is_some();
        let shared = reuse.shared;
        Some(match lease {
            Some(lease) => Plan::Copy {
                source,
                shared,
                lease,
            },
            None => Plan::Continue { source, shared },
        })
    }

    /// A vacant slot, or one that an idle prompt gives up. Nothing when all are in use.
    pub(super) async fn spare(&self) -> Option<Lease> {
        loop {
            let freed = self.pool.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            {
                let mut table = lock(&self.pool.table);
                self.sweep(&mut table);
                if let Some(lease) = self.lease(&mut table) {
                    return Some(lease);
                }
                if table.count(SlotState::Evicting) == 0 {
                    let (slot, id) = table.least_needed(None)?;
                    self.dismiss(&mut table, slot, id);
                }
            }
            tokio::select! {
                () = &mut freed => {}
                () = self.requests.closed() => return None,
            }
        }
    }
}
