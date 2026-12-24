use std::path::Path;

use crate::sys::{
    LlamaContext, LlamaContextConfig, LlamaError, LlamaModel, LlamaModelConfig, LlamaRuntime,
    PINNED_LLAMA_BUILD,
};
use lattice_harness_api::model::SamplingParams;

use crate::sampler::{AllowListMask, SamplerChain, TokenMask};

pub struct NativeLlamaSession<'m> {
    ctx: LlamaContext<'m>,
}

#[derive(Debug)]
pub struct NativeLlamaEngine {
    runtime: LlamaRuntime,
}

impl NativeLlamaEngine {
    pub fn is_available() -> bool {
        LlamaRuntime::is_available()
    }

    pub fn pinned_build() -> u32 {
        PINNED_LLAMA_BUILD
    }

    pub fn init() -> Result<Self, LlamaError> {
        Ok(Self {
            runtime: LlamaRuntime::init()?,
        })
    }

    pub fn load_model(
        &self,
        path: &Path,
        config: LlamaModelConfig,
    ) -> Result<LlamaModel, LlamaError> {
        self.runtime.load_model(path, config)
    }
}

impl<'m> NativeLlamaSession<'m> {
    pub fn open(model: &'m LlamaModel, config: LlamaContextConfig) -> Result<Self, LlamaError> {
        Ok(Self {
            ctx: model.new_context(config)?,
        })
    }

    pub fn prefill_and_sample(
        &mut self,
        seq_id: i32,
        start_pos: i32,
        tokens: &[i32],
        sampling: SamplingParams,
        allowed_tokens: Option<Vec<u32>>,
    ) -> Result<u32, LlamaError> {
        self.ctx.decode_tokens(seq_id, start_pos, tokens)?;
        let logits = self.ctx.last_logits()?;
        let recent: Vec<u32> = tokens
            .iter()
            .filter_map(|&tok| u32::try_from(tok).ok())
            .collect();
        let mask = allowed_tokens.map(AllowListMask::new);
        let mask_ref = mask.as_ref().map(|m| m as &dyn TokenMask);
        let mut chain = SamplerChain::from_params(sampling);
        chain
            .sample(logits, &recent, mask_ref)
            .ok_or_else(|| LlamaError::SequenceOpFailed("no valid token under sampler mask".into()))
    }

    pub fn decode_logits(
        &mut self,
        seq_id: i32,
        start_pos: i32,
        tokens: &[i32],
    ) -> Result<Vec<f32>, LlamaError> {
        self.ctx.decode_tokens(seq_id, start_pos, tokens)?;
        Ok(self.ctx.last_logits()?.to_vec())
    }

    pub fn fork_sequence(&mut self, src_seq: i32, dst_seq: i32) -> Result<(), LlamaError> {
        self.ctx.seq_cp(src_seq, dst_seq, 0, -1)
    }

    /// Drops the positions from `new_len` on. Answers `false`, with nothing changed, when the
    /// model can't go back that far.
    ///
    /// A sliding-window layer keeps only its last positions. Removing newer ones then leaves a
    /// window with holes, which llama.cpp allows and which gives wrong answers.
    pub fn rewind_sequence(
        &mut self,
        seq_id: i32,
        new_len: i32,
        swa_window: u32,
    ) -> Result<bool, LlamaError> {
        if swa_window > 0 && new_len > 0 {
            let oldest = self.ctx.seq_pos_min(seq_id)?;
            if !window_survives(oldest, new_len, swa_window) {
                return Ok(false);
            }
        }
        self.ctx.seq_rm(seq_id, new_len, -1)
    }

    pub fn delete_sequence(&mut self, seq_id: i32) -> Result<bool, LlamaError> {
        self.ctx.seq_rm(seq_id, -1, -1)
    }

    pub fn save_state(
        &mut self,
        path: &Path,
        seq_id: i32,
        tokens: &[i32],
    ) -> Result<usize, LlamaError> {
        self.ctx.state_seq_save_file(path, seq_id, tokens)
    }

    pub fn restore_state(
        &mut self,
        path: &Path,
        dst_seq_id: i32,
        max_tokens: usize,
    ) -> Result<(usize, Vec<i32>), LlamaError> {
        self.ctx.state_seq_load_file(path, dst_seq_id, max_tokens)
    }
}

fn window_survives(oldest: Option<i32>, new_len: i32, swa_window: u32) -> bool {
    let window = i32::try_from(swa_window).unwrap_or(i32::MAX);
    match oldest {
        None => false,
        Some(0) => true,
        Some(oldest) => oldest < new_len.saturating_sub(window),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rewind_needs_the_whole_window_before_its_target() {
        assert!(window_survives(Some(0), 10, 2048));
        assert!(window_survives(Some(951), 3000, 2048));
        assert!(!window_survives(Some(952), 3000, 2048));
        assert!(!window_survives(Some(1), 1500, 2048));
        assert!(!window_survives(None, 10, 2048));
    }

    #[test]
    fn pinned_build_matches_manifest() {
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../lattice-backends/data/llama_server_pin.json"
        ))
        .expect("valid llama.cpp pin");
        assert_eq!(manifest["build"], NativeLlamaEngine::pinned_build());
    }

    #[cfg(not(feature = "native-llama"))]
    #[test]
    fn engine_reports_unavailable_without_native_feature() {
        assert!(!NativeLlamaEngine::is_available());
        assert_eq!(
            NativeLlamaEngine::init().unwrap_err(),
            LlamaError::Unavailable
        );
    }
}
