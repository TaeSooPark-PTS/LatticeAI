//! The check that a prompt continued from a checkpoint answers like the same prompt read whole.
//!
//! Models that can't take tokens back are cached by copying a sequence, and whether the copy is
//! exact depends on the model. So no request starts from a checkpoint before one comparison on
//! the loaded model came out equal, and none ever does after one that didn't.

use lattice_base::resource::{kv::SlotState, tasks, WorkClass};
use lattice_base::runtime::lock;
use lattice_harness_api::model::SamplingParams;
use lattice_harness_api::HarnessResult;
use lattice_ipc_proto::engine::{EngineCommand as Cmd, EngineReply as Reply};

use super::pool::{Held, Trust};
use super::sequence::Sequence;
use super::{ipc, NativeEngine};

const COMPARED_TOKENS: u32 = 8;
const TAIL_TOKENS: usize = 16;

impl NativeEngine {
    /// Starts the comparison if this model still needs one and has a checkpoint to compare.
    pub(super) fn check_parity(&self) {
        let pool = &self.pool;
        if !pool.append_only()
            || pool.trust() != Trust::Unproven
            || lock(&pool.table).idle_checkpoint().is_none()
            || !pool.judge(Trust::Unproven, Trust::Checking)
        {
            return;
        }
        let engine = self.clone();
        tasks::spawn("engine.parity", WorkClass::Background, async move {
            let verdict = match engine.compare().await {
                Ok(None) => Trust::Unproven,
                Ok(Some(true)) => Trust::Proven,
                Ok(Some(false)) | Err(_) => Trust::Disabled,
            };
            engine.pool.judge(Trust::Checking, verdict);
            if verdict == Trust::Disabled {
                engine.drop_checkpoints();
            }
        });
    }

    fn drop_checkpoints(&self) {
        let mut table = lock(&self.pool.table);
        while let Some((slot, id, _)) = table.idle_checkpoint() {
            self.dismiss(&mut table, slot, id);
        }
    }

    /// Whether both ways gave the same tokens, or nothing if the engine is needed for requests.
    async fn compare(&self) -> HarnessResult<Option<bool>> {
        let source = {
            let mut table = lock(&self.pool.table);
            if table.count(SlotState::InFlight) > 0 {
                return Ok(None);
            }
            let Some((slot, id, key)) = table.idle_checkpoint() else {
                return Ok(None);
            };
            let Some(tokens) = table.claim(slot, &key) else {
                return Ok(None);
            };
            let held = Held {
                engine: self.clone(),
                slot,
                id,
                parked: false,
            };
            let mut source = Sequence::new(held, tokens, Some(key));
            source.checkpoint = true;
            source
        };
        let mut whole = source.tokens.clone();
        whole.extend_from_within(..TAIL_TOKENS.min(source.tokens.len()));
        let Some(lease) = self.spare().await else {
            return Ok(None);
        };
        let mut copy = self.copy(&source, lease).await?;
        copy.key = None;
        copy.append(&whole[source.tokens.len()..]).await?;
        let copied = self.greedy(copy).await?;
        let Some(lease) = self.spare().await else {
            return Ok(None);
        };
        let read = self.create(lease, whole, None).await?;
        Ok(Some(copied == self.greedy(read).await?))
    }

    async fn greedy(&self, sequence: Sequence) -> HarnessResult<Vec<u32>> {
        let reply = self
            .call(Cmd::Generate {
                seq_id: sequence.held.id,
                sampling: SamplingParams {
                    temperature: 0.0,
                    ..SamplingParams::default()
                },
                max_tokens: COMPARED_TOKENS,
                stop: Vec::new(),
                constraint: None,
            })
            .await?;
        match reply {
            Reply::Generated { tokens, .. } => Ok(tokens),
            _ => Err(ipc("expected generated text")),
        }
    }
}
