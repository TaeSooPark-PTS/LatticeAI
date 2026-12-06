use std::fmt;

#[cfg(feature = "native-llama")]
mod native;
#[cfg(not(feature = "native-llama"))]
mod stub;

#[cfg(feature = "native-llama")]
pub use native::{LlamaContext, LlamaModel, LlamaRuntime};
#[cfg(not(feature = "native-llama"))]
pub use stub::{LlamaContext, LlamaModel, LlamaRuntime};

pub const PINNED_LLAMA_BUILD: u32 = 9270;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlamaError {
    Unavailable,
    InvalidInput(String),
    ModelLoadFailed(String),
    ContextInitFailed,
    DecodeFailed(i32),
    SequenceOpFailed(String),
    StateIoFailed(String),
    TokenizeFailed(i32),
}

impl fmt::Display for LlamaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => write!(f, "native llama.cpp FFI feature is not enabled"),
            Self::InvalidInput(msg) => write!(f, "invalid llama input: {msg}"),
            Self::ModelLoadFailed(path) => write!(f, "failed to load llama model: {path}"),
            Self::ContextInitFailed => write!(f, "failed to initialize llama context"),
            Self::DecodeFailed(code) => write!(f, "llama_decode failed with status {code}"),
            Self::SequenceOpFailed(msg) => write!(f, "llama sequence operation failed: {msg}"),
            Self::StateIoFailed(msg) => write!(f, "llama sequence state I/O failed: {msg}"),
            Self::TokenizeFailed(code) => write!(f, "llama_tokenize failed with status {code}"),
        }
    }
}

impl std::error::Error for LlamaError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LlamaModelConfig {
    pub n_gpu_layers: i32,
    pub use_mmap: bool,
    pub use_mlock: bool,
}

impl Default for LlamaModelConfig {
    fn default() -> Self {
        Self {
            n_gpu_layers: 0,
            use_mmap: true,
            use_mlock: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LlamaContextConfig {
    pub n_ctx: u32,
    pub n_batch: u32,
    pub n_ubatch: u32,
    pub n_seq_max: u32,
    pub n_threads: i32,
    pub n_threads_batch: i32,
    pub offload_kqv: bool,
    pub op_offload: bool,
}

impl Default for LlamaContextConfig {
    fn default() -> Self {
        Self {
            n_ctx: 2048,
            n_batch: 512,
            n_ubatch: 512,
            n_seq_max: 4,
            n_threads: 4,
            n_threads_batch: 4,
            offload_kqv: true,
            op_offload: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_configs_have_safe_bounds() {
        let model = LlamaModelConfig::default();
        assert!(model.use_mmap);
        assert!(!model.use_mlock);
        let ctx = LlamaContextConfig::default();
        assert!(ctx.n_ctx >= 512);
        assert!(ctx.n_seq_max >= 1);
        assert_eq!(PINNED_LLAMA_BUILD, 9270);
    }

    #[cfg(not(feature = "native-llama"))]
    #[test]
    fn stub_reports_unavailable_cleanly() {
        assert!(!LlamaRuntime::is_available());
        assert_eq!(LlamaRuntime::init().unwrap_err(), LlamaError::Unavailable);
    }
}
