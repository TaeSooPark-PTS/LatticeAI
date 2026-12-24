use std::path::Path;

use crate::ffi_backend::NativeLlamaSession;
use crate::sys::LlamaModel;

pub trait EngineRuntime {
    fn vocab_size(&self) -> usize;
    /// Tokens the sliding-window layers look back over, zero when every layer keeps all of them.
    fn swa_window(&self) -> u32;
    fn tokenize(
        &self,
        text: &str,
        add_special: bool,
        parse_special: bool,
    ) -> Result<Vec<u32>, String>;
    fn token_piece(&self, token: u32) -> Result<String, String>;
    fn is_eog(&self, token: u32) -> bool;
    fn decode(&mut self, slot: i32, start_pos: usize, tokens: &[u32]) -> Result<Vec<f32>, String>;
    fn copy_slot(&mut self, src: i32, dst: i32) -> Result<(), String>;
    /// Drops everything after the first `len` tokens, or fails with
    /// [`REWIND_UNSUPPORTED`](lattice_ipc_proto::engine::REWIND_UNSUPPORTED) and changes nothing.
    fn truncate_slot(&mut self, slot: i32, len: usize) -> Result<(), String>;
    fn clear_slot(&mut self, slot: i32) -> Result<(), String>;
    fn save_slot(&mut self, path: &Path, slot: i32, tokens: &[u32]) -> Result<u64, String>;
    fn restore_slot(
        &mut self,
        path: &Path,
        slot: i32,
        max_tokens: usize,
    ) -> Result<Vec<u32>, String>;
}

pub enum NoRuntime {}

impl EngineRuntime for NoRuntime {
    fn vocab_size(&self) -> usize {
        match *self {}
    }

    fn swa_window(&self) -> u32 {
        match *self {}
    }

    fn tokenize(&self, _: &str, _: bool, _: bool) -> Result<Vec<u32>, String> {
        match *self {}
    }

    fn token_piece(&self, _: u32) -> Result<String, String> {
        match *self {}
    }

    fn is_eog(&self, _: u32) -> bool {
        match *self {}
    }

    fn decode(&mut self, _: i32, _: usize, _: &[u32]) -> Result<Vec<f32>, String> {
        match *self {}
    }

    fn copy_slot(&mut self, _: i32, _: i32) -> Result<(), String> {
        match *self {}
    }

    fn truncate_slot(&mut self, _: i32, _: usize) -> Result<(), String> {
        match *self {}
    }

    fn clear_slot(&mut self, _: i32) -> Result<(), String> {
        match *self {}
    }

    fn save_slot(&mut self, _: &Path, _: i32, _: &[u32]) -> Result<u64, String> {
        match *self {}
    }

    fn restore_slot(&mut self, _: &Path, _: i32, _: usize) -> Result<Vec<u32>, String> {
        match *self {}
    }
}

pub struct NativeRuntime<'m> {
    model: &'m LlamaModel,
    session: NativeLlamaSession<'m>,
}

impl<'m> NativeRuntime<'m> {
    pub fn new(model: &'m LlamaModel, session: NativeLlamaSession<'m>) -> Self {
        Self { model, session }
    }
}

fn to_i32(tokens: &[u32]) -> Vec<i32> {
    tokens
        .iter()
        .filter_map(|&t| i32::try_from(t).ok())
        .collect()
}

fn to_u32(tokens: Vec<i32>) -> Vec<u32> {
    tokens
        .into_iter()
        .filter_map(|t| u32::try_from(t).ok())
        .collect()
}

fn pos(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

impl EngineRuntime for NativeRuntime<'_> {
    fn vocab_size(&self) -> usize {
        self.model.vocab_size()
    }

    fn swa_window(&self) -> u32 {
        self.model.swa_window()
    }

    fn tokenize(
        &self,
        text: &str,
        add_special: bool,
        parse_special: bool,
    ) -> Result<Vec<u32>, String> {
        self.model
            .tokenize(text, add_special, parse_special)
            .map(to_u32)
            .map_err(|err| err.to_string())
    }

    fn token_piece(&self, token: u32) -> Result<String, String> {
        let token = i32::try_from(token).map_err(|_| format!("token {token} out of range"))?;
        self.model
            .token_to_piece(token, false)
            .map_err(|err| err.to_string())
    }

    fn is_eog(&self, token: u32) -> bool {
        i32::try_from(token).is_ok_and(|token| self.model.is_eog(token))
    }

    fn decode(&mut self, slot: i32, start_pos: usize, tokens: &[u32]) -> Result<Vec<f32>, String> {
        self.session
            .decode_logits(slot, pos(start_pos), &to_i32(tokens))
            .map_err(|err| err.to_string())
    }

    fn copy_slot(&mut self, src: i32, dst: i32) -> Result<(), String> {
        self.session
            .fork_sequence(src, dst)
            .map_err(|err| err.to_string())
    }

    fn truncate_slot(&mut self, slot: i32, len: usize) -> Result<(), String> {
        if self
            .session
            .rewind_sequence(slot, pos(len), self.model.swa_window())
            .map_err(|err| err.to_string())?
        {
            Ok(())
        } else {
            Err(lattice_ipc_proto::engine::REWIND_UNSUPPORTED.into())
        }
    }

    fn clear_slot(&mut self, slot: i32) -> Result<(), String> {
        self.session
            .delete_sequence(slot)
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    fn save_slot(&mut self, path: &Path, slot: i32, tokens: &[u32]) -> Result<u64, String> {
        self.session
            .save_state(path, slot, &to_i32(tokens))
            .map(|bytes| bytes as u64)
            .map_err(|err| err.to_string())
    }

    fn restore_slot(
        &mut self,
        path: &Path,
        slot: i32,
        max_tokens: usize,
    ) -> Result<Vec<u32>, String> {
        self.session
            .restore_state(path, slot, max_tokens)
            .map(|(_, tokens)| to_u32(tokens))
            .map_err(|err| err.to_string())
    }
}
