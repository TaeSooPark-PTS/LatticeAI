use std::sync::OnceLock;

use lattice_harness_api::{HarnessError, HarnessResult};
use ort::environment::{Environment, GlobalThreadPoolOptions};
use ort::session::builder::{AutoDevicePolicy, SessionBuilder};
use ort::session::Session;

/// The most threads that recognition and synthesis share.
const MAX_SHARED_THREADS: usize = 4;

static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();

pub fn engine_error(detail: impl std::fmt::Display) -> HarnessError {
    HarnessError::Backend {
        backend: "onnx".into(),
        detail: detail.to_string(),
        transient: false,
    }
}

/// Threads for one recognition or synthesis.
pub fn shared_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    (cores / 2).clamp(1, MAX_SHARED_THREADS)
}

fn build() -> ort::Result<Environment> {
    let threads = GlobalThreadPoolOptions::default()
        .with_intra_threads(shared_threads())?
        .with_inter_threads(1)?
        .with_spin_control(false)?;
    ort::init()
        .with_name("lattice-inferd")
        .with_telemetry(false)
        .with_global_thread_pool(threads)
        .build()
}

fn environment() -> HarnessResult<&'static Environment> {
    ENVIRONMENT
        .get_or_init(|| build().map_err(|error| error.to_string()))
        .as_ref()
        .map_err(|detail| engine_error(format!("onnx runtime unavailable: {detail}")))
}

fn builder() -> HarnessResult<SessionBuilder> {
    let builder = Session::builder(environment()?).map_err(engine_error)?;
    // WHY: left alone, ONNX Runtime may pick CoreML, which writes files that this sandbox forbids.
    builder
        .with_auto_device(AutoDevicePolicy::PreferCPU)
        .map_err(engine_error)
}

/// Opens a model that computes on the threads that every such model shares.
pub fn open_shared(model: &[u8]) -> HarnessResult<Session> {
    builder()?.commit_from_memory(model).map_err(engine_error)
}

/// Opens a small model that computes on the calling thread alone, on the processor. It never
/// waits behind recognition or synthesis.
pub fn open_realtime(model: &[u8]) -> HarnessResult<Session> {
    let alone = builder()?
        .with_independent_thread_pool()
        .map_err(engine_error)?;
    let single = alone.with_intra_threads(1).map_err(engine_error)?;
    let mut single = single.with_inter_threads(1).map_err(engine_error)?;
    single.commit_from_memory(model).map_err(engine_error)
}
