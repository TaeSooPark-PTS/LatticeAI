use std::path::Path;

use super::{LlamaContextConfig, LlamaError, LlamaModelConfig};

#[derive(Debug)]
pub struct LlamaRuntime;

impl LlamaRuntime {
    pub fn is_available() -> bool {
        false
    }

    pub fn init() -> Result<Self, LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn load_model(
        &self,
        _path: &Path,
        _config: LlamaModelConfig,
    ) -> Result<LlamaModel, LlamaError> {
        Err(LlamaError::Unavailable)
    }
}

pub struct LlamaModel;

impl LlamaModel {
    pub fn vocab_size(&self) -> usize {
        0
    }

    pub fn swa_window(&self) -> u32 {
        0
    }

    pub fn tokenize(
        &self,
        _text: &str,
        _add_special: bool,
        _parse_special: bool,
    ) -> Result<Vec<i32>, LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn is_eog(&self, _token: i32) -> bool {
        false
    }

    pub fn token_to_piece(&self, _token: i32, _special: bool) -> Result<String, LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn new_context(&self, _config: LlamaContextConfig) -> Result<LlamaContext<'_>, LlamaError> {
        Err(LlamaError::Unavailable)
    }
}

pub struct LlamaContext<'m> {
    _marker: std::marker::PhantomData<&'m LlamaModel>,
}

impl<'m> LlamaContext<'m> {
    pub fn decode_tokens(
        &mut self,
        _seq_id: i32,
        _start_pos: i32,
        _tokens: &[i32],
    ) -> Result<(), LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn last_logits(&self) -> Result<&[f32], LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn seq_cp(
        &mut self,
        _src_seq: i32,
        _dst_seq: i32,
        _p0: i32,
        _p1: i32,
    ) -> Result<(), LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn seq_rm(&mut self, _seq_id: i32, _p0: i32, _p1: i32) -> Result<bool, LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn seq_pos_min(&self, _seq_id: i32) -> Result<Option<i32>, LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn state_seq_save_file(
        &mut self,
        _path: &Path,
        _seq_id: i32,
        _tokens: &[i32],
    ) -> Result<usize, LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn state_seq_load_file(
        &mut self,
        _path: &Path,
        _dst_seq_id: i32,
        _max_tokens: usize,
    ) -> Result<(usize, Vec<i32>), LlamaError> {
        Err(LlamaError::Unavailable)
    }

    pub fn set_threads(&mut self, _n_threads: i32, _n_threads_batch: i32) {}
}
