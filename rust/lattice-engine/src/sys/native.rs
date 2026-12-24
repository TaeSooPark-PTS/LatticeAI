use std::ffi::CString;
use std::marker::PhantomData;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::Once;

use super::{LlamaContextConfig, LlamaError, LlamaModelConfig};

mod ffi {
    include!(concat!(env!("OUT_DIR"), "/llama_bindings.rs"));
}

static BACKEND_INIT: Once = Once::new();

#[derive(Debug)]
pub struct LlamaRuntime {
    _private: (),
}

impl LlamaRuntime {
    pub fn is_available() -> bool {
        true
    }

    pub fn init() -> Result<Self, LlamaError> {
        // SAFETY: `llama_backend_init` takes no arguments and `call_once` guarantees it runs exactly once per process.
        BACKEND_INIT.call_once(|| unsafe {
            ffi::llama_backend_init();
        });
        Ok(Self { _private: () })
    }

    pub fn load_model(
        &self,
        path: &Path,
        config: LlamaModelConfig,
    ) -> Result<LlamaModel, LlamaError> {
        let c_path = path_to_cstring(path)?;
        // SAFETY: `llama_model_default_params` takes no arguments and returns a plain struct by value.
        let mut params = unsafe { ffi::llama_model_default_params() };
        let mut no_devices: [ffi::GgmlBackendDevT; 1] = [std::ptr::null_mut()];
        if config.n_gpu_layers == 0 {
            params.devices = no_devices.as_mut_ptr();
        }
        params.n_gpu_layers = config.n_gpu_layers;
        params.load_mode = match (config.use_mmap, config.use_mlock) {
            (true, true) => ffi::LLAMA_LOAD_MODE_MMAP_MLOCK,
            (true, false) => ffi::LLAMA_LOAD_MODE_MMAP,
            (false, true) => ffi::LLAMA_LOAD_MODE_MLOCK,
            (false, false) => ffi::LLAMA_LOAD_MODE_NONE,
        };
        // SAFETY: `c_path` is a live NUL-terminated path and `params.devices` (when set) points at `no_devices`, which outlives the call.
        let ptr = unsafe { ffi::llama_model_load_from_file(c_path.as_ptr(), params) };
        let model = NonNull::new(ptr)
            .ok_or_else(|| LlamaError::ModelLoadFailed(path.display().to_string()))?;
        // SAFETY: `model` is a non-null model just loaded and owned by this function.
        let vocab = unsafe { ffi::llama_model_get_vocab(model.as_ptr()) };
        let vocab_size = if vocab.is_null() {
            0
        } else {
            // SAFETY: `vocab` is non-null and owned by the live model.
            let count = unsafe { ffi::llama_vocab_n_tokens(vocab) };
            usize::try_from(count).unwrap_or(0)
        };
        if vocab_size == 0 {
            // SAFETY: `model` is owned by this function, has not been wrapped yet, and is freed exactly once on this error path.
            unsafe { ffi::llama_model_free(model.as_ptr()) };
            return Err(LlamaError::ModelLoadFailed(path.display().to_string()));
        }
        Ok(LlamaModel {
            ptr: model,
            vocab_size,
        })
    }
}

pub struct LlamaModel {
    ptr: NonNull<ffi::LlamaModel>,
    vocab_size: usize,
}

// SAFETY: A llama.cpp model is immutable after loading and is designed to be shared by contexts on other threads; LlamaModel owns the only pointer to it.
unsafe impl Send for LlamaModel {}
// SAFETY: Shared access only performs read-only llama.cpp calls (vocab lookups, context creation), which the library supports concurrently on one model.
unsafe impl Sync for LlamaModel {}

impl Drop for LlamaModel {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is the model this value exclusively owns, and every LlamaContext borrowing it has been dropped (enforced by the `'m` lifetime).
        unsafe {
            ffi::llama_model_free(self.ptr.as_ptr());
        }
    }
}

impl LlamaModel {
    pub fn vocab_size(&self) -> usize {
        self.vocab_size
    }

    /// Tokens the sliding-window layers look back over, zero when the model has none.
    pub fn swa_window(&self) -> u32 {
        // SAFETY: `self.ptr` is a live model owned by this value.
        let window = unsafe { ffi::llama_model_n_swa(self.ptr.as_ptr()) };
        u32::try_from(window).unwrap_or(0)
    }

    pub fn tokenize(
        &self,
        text: &str,
        add_special: bool,
        parse_special: bool,
    ) -> Result<Vec<i32>, LlamaError> {
        let text_len = i32::try_from(text.len())
            .map_err(|_| LlamaError::InvalidInput("text length exceeds i32::MAX".into()))?;
        // SAFETY: `self.ptr` is a live model owned by this value.
        let vocab = unsafe { ffi::llama_model_get_vocab(self.ptr.as_ptr()) };
        if vocab.is_null() {
            return Err(LlamaError::TokenizeFailed(-1));
        }
        let initial_cap = text.len().saturating_add(16).max(32);
        let cap_i32 = i32::try_from(initial_cap)
            .map_err(|_| LlamaError::InvalidInput("token buffer exceeds i32::MAX".into()))?;
        let mut out = vec![0i32; initial_cap];
        // SAFETY: `vocab` belongs to the live model, `text` is a live byte slice of `text_len` bytes, and `out` owns `cap_i32` writable slots.
        let mut count = unsafe {
            ffi::llama_tokenize(
                vocab,
                text.as_ptr().cast(),
                text_len,
                out.as_mut_ptr(),
                cap_i32,
                add_special,
                parse_special,
            )
        };
        if count < 0 {
            if count == i32::MIN {
                return Err(LlamaError::TokenizeFailed(count));
            }
            let needed = usize::try_from(-count).map_err(|_| LlamaError::TokenizeFailed(count))?;
            let needed_i32 =
                i32::try_from(needed).map_err(|_| LlamaError::TokenizeFailed(count))?;
            out.resize(needed, 0);
            // SAFETY: `out` was resized to `needed` slots and that exact capacity is passed; the other arguments are unchanged from the first call.
            count = unsafe {
                ffi::llama_tokenize(
                    vocab,
                    text.as_ptr().cast(),
                    text_len,
                    out.as_mut_ptr(),
                    needed_i32,
                    add_special,
                    parse_special,
                )
            };
        }
        if count < 0 {
            return Err(LlamaError::TokenizeFailed(count));
        }
        let len = usize::try_from(count).map_err(|_| LlamaError::TokenizeFailed(count))?;
        out.truncate(len);
        Ok(out)
    }

    pub fn is_eog(&self, token: i32) -> bool {
        // SAFETY: `self.ptr` is a live model owned by this value.
        let vocab = unsafe { ffi::llama_model_get_vocab(self.ptr.as_ptr()) };
        if vocab.is_null() {
            return false;
        }
        // SAFETY: `vocab` is non-null and owned by the live model; the call only reads token attributes.
        unsafe { ffi::llama_vocab_is_eog(vocab, token) }
    }

    pub fn token_to_piece(&self, token: i32, special: bool) -> Result<String, LlamaError> {
        // SAFETY: `self.ptr` is a live model owned by this value.
        let vocab = unsafe { ffi::llama_model_get_vocab(self.ptr.as_ptr()) };
        if vocab.is_null() {
            return Err(LlamaError::TokenizeFailed(-1));
        }
        let mut buf = vec![0u8; 64];
        // SAFETY: `vocab` belongs to the live model and `buf` owns exactly the number of writable bytes passed.
        let mut count = unsafe {
            ffi::llama_token_to_piece(
                vocab,
                token,
                buf.as_mut_ptr().cast(),
                i32::try_from(buf.len()).unwrap_or(64),
                0,
                special,
            )
        };
        if count < 0 {
            if count == i32::MIN {
                return Err(LlamaError::TokenizeFailed(count));
            }
            let needed = usize::try_from(-count).map_err(|_| LlamaError::TokenizeFailed(count))?;
            let needed_i32 =
                i32::try_from(needed).map_err(|_| LlamaError::TokenizeFailed(count))?;
            buf.resize(needed, 0);
            // SAFETY: `buf` was resized to `needed` bytes and that exact length is passed.
            count = unsafe {
                ffi::llama_token_to_piece(
                    vocab,
                    token,
                    buf.as_mut_ptr().cast(),
                    needed_i32,
                    0,
                    special,
                )
            };
        }
        if count < 0 {
            return Err(LlamaError::TokenizeFailed(count));
        }
        let len = usize::try_from(count).map_err(|_| LlamaError::TokenizeFailed(count))?;
        buf.truncate(len);
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    pub fn new_context(&self, config: LlamaContextConfig) -> Result<LlamaContext<'_>, LlamaError> {
        if config.n_ctx == 0 || config.n_batch == 0 || config.n_seq_max == 0 {
            return Err(LlamaError::InvalidInput(
                "n_ctx, n_batch, and n_seq_max must be > 0".into(),
            ));
        }
        // SAFETY: `llama_context_default_params` takes no arguments and returns a plain struct by value.
        let mut params = unsafe { ffi::llama_context_default_params() };
        params.n_ctx = config.n_ctx;
        params.n_batch = config.n_batch;
        params.n_ubatch = config.n_ubatch.min(config.n_batch);
        params.n_seq_max = config.n_seq_max;
        params.n_threads = config.n_threads.max(1);
        params.n_threads_batch = config.n_threads_batch.max(1);
        params.offload_kqv = config.offload_kqv;
        params.op_offload = config.op_offload;
        params.swa_full = false;
        // SAFETY: `self.ptr` is a live model that outlives the returned context through the `'m` lifetime, and `params` is fully initialised.
        let ptr = unsafe { ffi::llama_init_from_model(self.ptr.as_ptr(), params) };
        let ctx = NonNull::new(ptr).ok_or(LlamaError::ContextInitFailed)?;
        Ok(LlamaContext {
            ptr: ctx,
            vocab_size: self.vocab_size,
            n_seq_max: config.n_seq_max,
            _model: PhantomData,
        })
    }
}

struct OwnedBatch {
    raw: ffi::LlamaBatch,
    capacity: usize,
}

impl OwnedBatch {
    fn new(capacity: usize) -> Result<Self, LlamaError> {
        let cap_i32 = i32::try_from(capacity)
            .map_err(|_| LlamaError::InvalidInput("batch capacity exceeds i32::MAX".into()))?;
        // SAFETY: `llama_batch_init` takes plain sizes and returns arrays that are null-checked before any use.
        let raw = unsafe { ffi::llama_batch_init(cap_i32, 0, 1) };
        if raw.token.is_null()
            || raw.pos.is_null()
            || raw.n_seq_id.is_null()
            || raw.seq_id.is_null()
            || raw.logits.is_null()
        {
            // SAFETY: `raw` came from llama_batch_init and has not been wrapped, so it is freed exactly once on this error path.
            unsafe { ffi::llama_batch_free(raw) };
            return Err(LlamaError::InvalidInput(
                "llama_batch_init returned null".into(),
            ));
        }
        Ok(Self { raw, capacity })
    }

    fn populate(&mut self, seq_id: i32, start_pos: i32, tokens: &[i32]) -> Result<(), LlamaError> {
        if tokens.len() > self.capacity {
            return Err(LlamaError::InvalidInput(
                "tokens exceed batch capacity".into(),
            ));
        }
        let n_tokens = i32::try_from(tokens.len())
            .map_err(|_| LlamaError::InvalidInput("token count exceeds i32::MAX".into()))?;
        let last = tokens.len().saturating_sub(1);
        // SAFETY: Every array in `raw` was allocated for `self.capacity` entries, `tokens.len()` was checked against that capacity, and each seq_id slot is null-checked before the write.
        unsafe {
            for (idx, &tok) in tokens.iter().enumerate() {
                let pos = start_pos
                    .checked_add(i32::try_from(idx).unwrap_or(i32::MAX))
                    .ok_or_else(|| LlamaError::InvalidInput("token position overflow".into()))?;
                *self.raw.token.add(idx) = tok;
                *self.raw.pos.add(idx) = pos;
                *self.raw.n_seq_id.add(idx) = 1;
                let seq_ptr = *self.raw.seq_id.add(idx);
                if seq_ptr.is_null() {
                    return Err(LlamaError::InvalidInput("batch seq_id slot is null".into()));
                }
                *seq_ptr = seq_id;
                *self.raw.logits.add(idx) = i8::from(idx == last);
            }
            self.raw.n_tokens = n_tokens;
        }
        Ok(())
    }
}

impl Drop for OwnedBatch {
    fn drop(&mut self) {
        // SAFETY: `self.raw` came from llama_batch_init and is owned solely by this value, so it is freed exactly once.
        unsafe {
            ffi::llama_batch_free(self.raw);
        }
    }
}

pub struct LlamaContext<'m> {
    ptr: NonNull<ffi::LlamaContext>,
    vocab_size: usize,
    n_seq_max: u32,
    _model: PhantomData<&'m LlamaModel>,
}

// SAFETY: A llama.cpp context may move between threads as long as only one uses it at a time, which `&mut self` on every mutating call guarantees.
unsafe impl Send for LlamaContext<'_> {}

impl Drop for LlamaContext<'_> {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is the context this value exclusively owns, freed exactly once before the model it borrows.
        unsafe {
            ffi::llama_free(self.ptr.as_ptr());
        }
    }
}

impl<'m> LlamaContext<'m> {
    fn validate_seq_id(&self, seq_id: i32) -> Result<(), LlamaError> {
        let max = i32::try_from(self.n_seq_max).unwrap_or(i32::MAX);
        if seq_id < 0 || seq_id >= max {
            return Err(LlamaError::InvalidInput(format!(
                "seq_id {seq_id} out of range 0..{max}"
            )));
        }
        Ok(())
    }

    pub fn decode_tokens(
        &mut self,
        seq_id: i32,
        start_pos: i32,
        tokens: &[i32],
    ) -> Result<(), LlamaError> {
        self.validate_seq_id(seq_id)?;
        if start_pos < 0 || tokens.is_empty() {
            return Err(LlamaError::InvalidInput(
                "start_pos must be >= 0 and tokens non-empty".into(),
            ));
        }
        let mut batch = OwnedBatch::new(tokens.len())?;
        batch.populate(seq_id, start_pos, tokens)?;
        // SAFETY: `self.ptr` is a live context used exclusively through `&mut self`, and `batch` was populated within its capacity.
        let status = unsafe { ffi::llama_decode(self.ptr.as_ptr(), batch.raw) };
        if status != 0 {
            return Err(LlamaError::DecodeFailed(status));
        }
        Ok(())
    }

    pub fn last_logits(&self) -> Result<&[f32], LlamaError> {
        // SAFETY: `self.ptr` is a live context; index -1 asks for the last token's logits.
        let ptr = unsafe { ffi::llama_get_logits_ith(self.ptr.as_ptr(), -1) };
        if ptr.is_null() {
            return Err(LlamaError::SequenceOpFailed("logits unavailable".into()));
        }
        // SAFETY: `ptr` is non-null and points at `vocab_size` floats owned by the context; the slice borrows `self`, and only `&mut self` calls can decode again and invalidate it.
        Ok(unsafe { std::slice::from_raw_parts(ptr, self.vocab_size) })
    }

    pub fn seq_cp(
        &mut self,
        src_seq: i32,
        dst_seq: i32,
        p0: i32,
        p1: i32,
    ) -> Result<(), LlamaError> {
        self.validate_seq_id(src_seq)?;
        self.validate_seq_id(dst_seq)?;
        // SAFETY: `self.ptr` is a live context.
        let mem = unsafe { ffi::llama_get_memory(self.ptr.as_ptr()) };
        if mem.is_null() {
            return Err(LlamaError::SequenceOpFailed("memory handle is null".into()));
        }
        // SAFETY: `mem` is the non-null memory of the live context and both sequence ids were validated against n_seq_max.
        unsafe {
            ffi::llama_memory_seq_cp(mem, src_seq, dst_seq, p0, p1);
        }
        Ok(())
    }

    pub fn seq_rm(&mut self, seq_id: i32, p0: i32, p1: i32) -> Result<bool, LlamaError> {
        if seq_id >= 0 {
            self.validate_seq_id(seq_id)?;
        }
        // SAFETY: `self.ptr` is a live context.
        let mem = unsafe { ffi::llama_get_memory(self.ptr.as_ptr()) };
        if mem.is_null() {
            return Err(LlamaError::SequenceOpFailed("memory handle is null".into()));
        }
        // SAFETY: `mem` is the non-null memory of the live context and `seq_id` is either -1 (all) or validated.
        Ok(unsafe { ffi::llama_memory_seq_rm(mem, seq_id, p0, p1) })
    }

    /// The smallest position every layer still holds for the sequence, or `None` when it is
    /// empty.
    pub fn seq_pos_min(&self, seq_id: i32) -> Result<Option<i32>, LlamaError> {
        self.validate_seq_id(seq_id)?;
        // SAFETY: `self.ptr` is a live context.
        let mem = unsafe { ffi::llama_get_memory(self.ptr.as_ptr()) };
        if mem.is_null() {
            return Err(LlamaError::SequenceOpFailed("memory handle is null".into()));
        }
        // SAFETY: `mem` is the non-null memory of the live context and `seq_id` was validated against n_seq_max.
        let pos = unsafe { ffi::llama_memory_seq_pos_min(mem, seq_id) };
        Ok((pos >= 0).then_some(pos))
    }

    pub fn state_seq_save_file(
        &mut self,
        path: &Path,
        seq_id: i32,
        tokens: &[i32],
    ) -> Result<usize, LlamaError> {
        self.validate_seq_id(seq_id)?;
        let c_path = path_to_cstring(path)?;
        // SAFETY: `self.ptr` is a live context, `c_path` a live NUL-terminated path, and `tokens` a live slice whose exact length is passed.
        let written = unsafe {
            ffi::llama_state_seq_save_file(
                self.ptr.as_ptr(),
                c_path.as_ptr(),
                seq_id,
                tokens.as_ptr(),
                tokens.len(),
            )
        };
        if written == 0 {
            return Err(LlamaError::StateIoFailed(format!(
                "failed to save sequence state to {}",
                path.display()
            )));
        }
        Ok(written)
    }

    pub fn state_seq_load_file(
        &mut self,
        path: &Path,
        dst_seq_id: i32,
        max_tokens: usize,
    ) -> Result<(usize, Vec<i32>), LlamaError> {
        self.validate_seq_id(dst_seq_id)?;
        if max_tokens == 0 {
            return Err(LlamaError::InvalidInput("max_tokens must be > 0".into()));
        }
        let c_path = path_to_cstring(path)?;
        let mut tokens = vec![0i32; max_tokens];
        let mut count_out: usize = 0;
        // SAFETY: `self.ptr` is a live context, `c_path` a live NUL-terminated path, `tokens` owns exactly the capacity passed, and `count_out` is writable.
        let read = unsafe {
            ffi::llama_state_seq_load_file(
                self.ptr.as_ptr(),
                c_path.as_ptr(),
                dst_seq_id,
                tokens.as_mut_ptr(),
                tokens.len(),
                &mut count_out,
            )
        };
        if read == 0 {
            return Err(LlamaError::StateIoFailed(format!(
                "failed to load sequence state from {}",
                path.display()
            )));
        }
        tokens.truncate(count_out.min(max_tokens));
        Ok((read, tokens))
    }

    pub fn set_threads(&mut self, n_threads: i32, n_threads_batch: i32) {
        // SAFETY: `self.ptr` is a live context used exclusively through `&mut self`; thread counts are plain values clamped to at least one.
        unsafe {
            ffi::llama_set_n_threads(self.ptr.as_ptr(), n_threads.max(1), n_threads_batch.max(1));
        }
    }
}

fn path_to_cstring(path: &Path) -> Result<CString, LlamaError> {
    let text = path
        .to_str()
        .ok_or_else(|| LlamaError::InvalidInput("path is not valid UTF-8".into()))?;
    CString::new(text).map_err(|_| LlamaError::InvalidInput("path contains interior NUL".into()))
}
