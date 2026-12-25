//! Mouse buttons and keys that are held down on a person's behalf.
//!
//! The ledger is plain shared memory. The control process writes a slot before
//! it presses anything, and a separate guard process reads the slots when the
//! control process dies or stops answering. A drag is cancelled with Escape
//! before the button is let go, because letting go first would drop the item.

use crate::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};

/// Inputs that can be held at once.
pub const SLOTS: usize = 8;
/// Interval between heartbeats while something is held.
pub const HEARTBEAT_MS: u64 = 50;
/// Silence after which the control process counts as hung.
pub const HANG_MS: u64 = 150;
/// Marks an initialized ledger, version included.
pub const MAGIC: u64 = 0x4c48_4c44_0001_0000;

const FREE: u32 = 0;
const INTENT: u32 = 1;
const POSTED: u32 = 2;
const RELEASING: u32 = 3;
const CLAIMING: u32 = 4;

fn may_be_down(state: u32) -> bool {
    !matches!(state, FREE | CLAIMING)
}

/// What a held input belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Press,
    Drag,
    Key,
}

impl Gesture {
    fn encode(self) -> u32 {
        match self {
            Self::Press => 0,
            Self::Drag => 1,
            Self::Key => 2,
        }
    }

    fn decode(raw: u32) -> Self {
        match raw {
            0 => Self::Press,
            2 => Self::Key,
            _ => Self::Drag,
        }
    }
}

/// One held input. All-zero memory is a free slot.
#[derive(Debug, Default)]
#[repr(C)]
pub struct HeldSlot {
    state: AtomicU32,
    gesture: AtomicU32,
    code: AtomicU32,
    reserved: AtomicU32,
    seq: AtomicU64,
    lease_generation: AtomicU64,
    heartbeat_ms: AtomicU64,
    x: AtomicU64,
    y: AtomicU64,
}

/// The shared record. Every field is atomic, so any mapping of it is safe to
/// read while the other process writes or after it was killed in the middle.
#[derive(Debug, Default)]
#[repr(C)]
pub struct HeldInputLedger {
    magic: AtomicU64,
    boot_high: AtomicU64,
    boot_low: AtomicU64,
    abort_epoch: AtomicU64,
    worker_pid: AtomicU64,
    worker_start: AtomicU64,
    needs_review: AtomicU64,
    guard_beat_ms: AtomicU64,
    slots: [HeldSlot; SLOTS],
}

/// A slot as read by the guard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeldInput {
    pub slot: usize,
    pub gesture: Gesture,
    pub code: u32,
    pub posted: bool,
    pub x: f64,
    pub y: f64,
}

/// Why nothing may be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldError {
    Full,
    Aborted,
    WrongState,
}

impl HeldInputLedger {
    /// Prepares the ledger for one worker, discarding any other boot's record.
    pub fn open_session(&self, boot_id: [u8; 16], pid: u32, start: u64) {
        let (high, low) = split(boot_id);
        for slot in &self.slots {
            slot.state.store(FREE, Ordering::Release);
        }
        self.boot_high.store(high, Ordering::Release);
        self.boot_low.store(low, Ordering::Release);
        self.worker_pid.store(u64::from(pid), Ordering::Release);
        self.worker_start.store(start, Ordering::Release);
        self.needs_review.store(0, Ordering::Release);
        self.magic.store(MAGIC, Ordering::Release);
    }

    /// Whether this record was written by this version in this boot.
    pub fn belongs_to(&self, boot_id: [u8; 16]) -> bool {
        self.magic.load(Ordering::Acquire) == MAGIC
            && (
                self.boot_high.load(Ordering::Acquire),
                self.boot_low.load(Ordering::Acquire),
            ) == split(boot_id)
    }

    pub fn worker(&self) -> (u32, u64) {
        (
            u32::try_from(self.worker_pid.load(Ordering::Acquire)).unwrap_or(0),
            self.worker_start.load(Ordering::Acquire),
        )
    }

    pub fn abort_epoch(&self) -> u64 {
        self.abort_epoch.load(Ordering::Acquire)
    }

    /// Refuses every later press. Whoever raised it sees each earlier one in [`held`](Self::held).
    pub fn raise_abort(&self) -> u64 {
        let epoch = self.abort_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        fence(Ordering::SeqCst);
        epoch
    }

    pub fn needs_review(&self) -> bool {
        self.needs_review.load(Ordering::Acquire) != 0
    }

    pub fn beat_guard(&self, now_ms: u64) {
        self.guard_beat_ms.store(now_ms, Ordering::Release);
    }

    /// Whether the guard answered recently enough to let anything be pressed.
    pub fn guard_alive(&self, now_ms: u64) -> bool {
        let last = self.guard_beat_ms.load(Ordering::Acquire);
        last != 0 && now_ms.saturating_sub(last) < HANG_MS
    }

    /// Records the intention to press before the press is posted.
    ///
    /// The slot is claimed before it is filled, so two presses never share one. The abort epoch
    /// is read again after the intention became visible: either this call is refused, or whoever
    /// raised the abort sees the slot.
    pub fn intend(
        &self,
        gesture: Gesture,
        code: u32,
        at: (f64, f64),
        lease_generation: u64,
        now_ms: u64,
        abort_epoch: u64,
    ) -> Result<usize, HoldError> {
        if self.abort_epoch() != abort_epoch {
            return Err(HoldError::Aborted);
        }
        for (index, slot) in self.slots.iter().enumerate() {
            let claimed =
                slot.state
                    .compare_exchange(FREE, CLAIMING, Ordering::AcqRel, Ordering::Acquire);
            if claimed.is_err() {
                continue;
            }
            slot.gesture.store(gesture.encode(), Ordering::Relaxed);
            slot.code.store(code, Ordering::Relaxed);
            slot.x.store(at.0.to_bits(), Ordering::Relaxed);
            slot.y.store(at.1.to_bits(), Ordering::Relaxed);
            slot.lease_generation
                .store(lease_generation, Ordering::Relaxed);
            slot.heartbeat_ms.store(now_ms, Ordering::Relaxed);
            slot.seq.fetch_add(1, Ordering::Relaxed);
            slot.state.store(INTENT, Ordering::Release);
            fence(Ordering::SeqCst);
            if self.abort_epoch() != abort_epoch {
                self.withdraw(index);
                return Err(HoldError::Aborted);
            }
            return Ok(index);
        }
        Err(HoldError::Full)
    }

    fn step(&self, slot: usize, from: u32, to: u32) -> Result<(), HoldError> {
        self.slots
            .get(slot)
            .ok_or(HoldError::WrongState)?
            .state
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| HoldError::WrongState)
    }

    /// The press was handed to the system.
    pub fn posted(&self, slot: usize) -> Result<(), HoldError> {
        self.step(slot, INTENT, POSTED)
    }

    /// Takes back an intention whose press was never posted, unless the guard claimed it.
    pub fn withdraw(&self, slot: usize) {
        let _claimed_by_guard = self.step(slot, INTENT, FREE);
    }

    /// Claims the release, so that worker and guard never both let go.
    pub fn claim_release(&self, slot: usize) -> Result<(), HoldError> {
        self.step(slot, POSTED, RELEASING)
            .or_else(|_| self.step(slot, INTENT, RELEASING))
    }

    /// The input is up again, or now belongs to the person.
    pub fn free(&self, slot: usize) {
        if let Some(slot) = self.slots.get(slot) {
            slot.state.store(FREE, Ordering::Release);
        }
    }

    /// Keeps held inputs alive and moves their last known position.
    pub fn beat(&self, slot: usize, at: (f64, f64), now_ms: u64) {
        if let Some(slot) = self.slots.get(slot) {
            slot.x.store(at.0.to_bits(), Ordering::Relaxed);
            slot.y.store(at.1.to_bits(), Ordering::Relaxed);
            slot.heartbeat_ms.store(now_ms, Ordering::Release);
        }
    }

    /// Every input that is or may be down.
    pub fn held(&self) -> Vec<HeldInput> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let state = slot.state.load(Ordering::Acquire);
                may_be_down(state).then(|| HeldInput {
                    slot: index,
                    gesture: Gesture::decode(slot.gesture.load(Ordering::Relaxed)),
                    code: slot.code.load(Ordering::Relaxed),
                    posted: state != INTENT,
                    x: f64::from_bits(slot.x.load(Ordering::Relaxed)),
                    y: f64::from_bits(slot.y.load(Ordering::Relaxed)),
                })
            })
            .collect()
    }

    /// Whether the guard has to step in.
    pub fn needs_recovery(&self, worker_alive: bool, now_ms: u64) -> bool {
        self.slots.iter().any(|slot| {
            may_be_down(slot.state.load(Ordering::Acquire))
                && (!worker_alive
                    || now_ms.saturating_sub(slot.heartbeat_ms.load(Ordering::Acquire)) >= HANG_MS)
        })
    }
}

fn split(boot_id: [u8; 16]) -> (u64, u64) {
    let whole = u128::from_be_bytes(boot_id);
    ((whole >> 64) as u64, whole as u64)
}

/// What the guard can do on one platform.
pub trait GuardPlatform {
    /// Ends the worker and reports whether it is gone.
    fn end_worker(&mut self, pid: u32, start: u64) -> bool;
    /// Whether the session sees this input as down.
    fn is_down(&mut self, input: &HeldInput) -> bool;
    /// Whether a person holds the same input on the real device.
    fn is_physically_down(&mut self, input: &HeldInput) -> bool;
    /// Presses and releases Escape.
    fn press_escape(&mut self) -> bool;
    /// Whether the drag is known to have ended.
    fn drag_cancelled(&mut self, input: &HeldInput) -> bool;
    /// Lets go of the input where it is.
    fn release(&mut self, input: &HeldInput) -> bool;
}

/// How one held input ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It was never down, so nothing was sent.
    NeverPressed,
    /// A person holds it, so it was left alone.
    LeftToPerson,
    /// It was let go.
    Released,
    /// It was let go without proof that the drag had ended.
    ReleasedUnproven,
    /// It could not be let go.
    Stuck,
}

/// Lets go of everything the worker left behind.
///
/// The run always ends in `needs_review` when anything had been held, because
/// what the application did with a broken gesture is unknown.
pub fn recover(
    ledger: &HeldInputLedger,
    platform: &mut dyn GuardPlatform,
) -> Result<Vec<(usize, Outcome)>, HoldError> {
    ledger.raise_abort();
    let (pid, start) = ledger.worker();
    if !platform.end_worker(pid, start) {
        return Err(HoldError::WrongState);
    }
    let held = ledger.held();
    if held.is_empty() {
        return Ok(Vec::new());
    }
    ledger.needs_review.store(1, Ordering::Release);
    let mut outcomes = Vec::with_capacity(held.len());
    for input in held {
        let _claimed = ledger.claim_release(input.slot);
        let outcome = if !platform.is_down(&input) {
            Outcome::NeverPressed
        } else if platform.is_physically_down(&input) {
            Outcome::LeftToPerson
        } else {
            let cancelled = input.gesture != Gesture::Drag
                || (platform.press_escape() && platform.drag_cancelled(&input));
            match (platform.release(&input), cancelled) {
                (true, true) => Outcome::Released,
                (true, false) => Outcome::ReleasedUnproven,
                (false, _) => Outcome::Stuck,
            }
        };
        if outcome != Outcome::Stuck {
            ledger.free(input.slot);
        }
        outcomes.push((input.slot, outcome));
    }
    Ok(outcomes)
}

#[cfg(kani)]
#[path = "held/proofs.rs"]
mod proofs;
