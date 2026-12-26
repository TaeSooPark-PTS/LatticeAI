//! The prompt slots of a local model: which prompt each holds and who may continue it.
//!
//! A slot is handed on only to a request with the same [`PrefixKey`], and only while nothing its
//! scope covers was withdrawn. Whether a slot still holds is asked when it is claimed, so a
//! withdrawal takes effect with the next request without visiting any slot.

pub mod keep;
pub mod prefix;
pub mod server;
pub mod slots;

pub use keep::{SlotKeeper, SlotPort, Transfer};
pub use prefix::{PrefixTree, BLOCK_TOKENS};
pub use server::{ServerSlots, SlotLease, SlotUse};
pub use slots::{Reuse, SlotState, SlotTable};

use sha2::{Digest, Sha256};

use crate::runtime::epoch::ScopedKey;

/// The model a cached prompt was evaluated by. Another model, tokenizer, chat template or cache
/// format reads the same cells differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EngineIdentity([u8; 32]);

impl EngineIdentity {
    pub fn new(model: &str, tokenizer: &str, template: &str, format: &str) -> Self {
        let mut hash = Sha256::new();
        for field in [model, tokenizer, template, format] {
            hash.update((field.len() as u64).to_le_bytes());
            hash.update(field.as_bytes());
        }
        Self(hash.finalize().into())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Everything two requests must share before one may continue the prompt of the other.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PrefixKey {
    pub engine: EngineIdentity,
    pub scope: ScopedKey,
}

impl PrefixKey {
    pub fn is_current(&self) -> bool {
        self.scope.is_current()
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub(crate) fn key(workspace: &str, who: &str) -> PrefixKey {
        PrefixKey {
            engine: EngineIdentity::new("model", "tokenizer", "chatml", "f16"),
            scope: ScopedKey::new(workspace, &[who]),
        }
    }
}
