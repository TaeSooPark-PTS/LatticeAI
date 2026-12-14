use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Response};
use axum::Router;
use serde_json::{json, Map, Value};

use lattice_base::inference::worker::{WorkerSeamClient, WorkerSeamError};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuReading {
    pub gpu_mem_gb: f64,
    pub gpu_mem_pct: f64,
}

pub type GpuFuture<'a> = Pin<Box<dyn std::future::Future<Output = Option<GpuReading>> + Send + 'a>>;

pub trait GpuSource: Send + Sync + 'static {
    fn read(&self) -> GpuFuture<'_>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoGpu;

impl GpuSource for NoGpu {
    fn read(&self) -> GpuFuture<'_> {
        Box::pin(async { None })
    }
}

#[derive(Debug, Clone)]
pub struct WorkerGpuSource {
    client: WorkerSeamClient,
}

impl WorkerGpuSource {
    pub fn new(origin: impl AsRef<str>) -> Result<Self, WorkerSeamError> {
        Ok(Self {
            client: WorkerSeamClient::new(origin)?.with_timeout(GPU_SEAM_TIMEOUT),
        })
    }

    pub fn with_client(client: WorkerSeamClient) -> Self {
        Self { client }
    }
}

impl GpuSource for WorkerGpuSource {
    fn read(&self) -> GpuFuture<'_> {
        Box::pin(async move {
            let payload = self.client.get_json(WORKER_SYSINFO_PATH).await.ok()?;
            gpu_from_worker_payload(&payload)
        })
    }
}

pub fn gpu_from_worker_payload(payload: &Value) -> Option<GpuReading> {
    Some(GpuReading {
        gpu_mem_gb: payload.get("gpu_mem_gb")?.as_f64()?,
        gpu_mem_pct: payload.get("gpu_mem_pct")?.as_f64()?,
    })
}

pub struct SysinfoState {
    pub gpu: Arc<dyn GpuSource>,
}

impl std::fmt::Debug for SysinfoState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SysinfoState { gpu: <seam> }")
    }
}

pub fn sysinfo_router(state: Arc<SysinfoState>) -> Router {
    Router::new()
        .route("/local/sysinfo", get_only(local_sysinfo))
        .with_state(state)
}

async fn local_sysinfo(State(state): State<Arc<SysinfoState>>) -> Response<Body> {
    let payload = probe_host_capacity(state.gpu.as_ref()).await;
    let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

pub async fn probe_host_capacity(gpu: &dyn GpuSource) -> Value {
    let mut cpu_pct = 0.0;
    let mut ram_pct = 0.0;
    let mut gpu_mem_gb = 0.0;
    let mut gpu_mem_pct = 0.0;
    let mut error: Option<String> = None;

    let cpu = sample_cpu_percent().await;
    let ram = lattice_sys::memory().used_percent();
    match (cpu, ram) {
        (Some(cpu), Some(ram)) => {
            cpu_pct = lattice_base::pytext::round_to(cpu, 1);
            ram_pct = lattice_base::pytext::round_to(ram, 1);
        }
        (None, _) => error = Some("CPU load is unavailable on this platform".into()),
        (_, None) => error = Some("memory use is unavailable on this platform".into()),
    }
    if error.is_none() {
        if let Some(reading) = gpu.read().await {
            gpu_mem_gb = reading.gpu_mem_gb;
            gpu_mem_pct = reading.gpu_mem_pct;
        }
    }

    let mut payload = Map::new();
    payload.insert("cpu_pct".into(), json!(cpu_pct));
    payload.insert("ram_pct".into(), json!(ram_pct));
    payload.insert("gpu_mem_pct".into(), json!(gpu_mem_pct));
    payload.insert("gpu_mem_gb".into(), json!(gpu_mem_gb));
    if let Some(message) = error {
        payload.insert("error".into(), json!(message));
    }
    payload.insert(
        "readiness".into(),
        json!(host_capacity_readiness(cpu_pct, ram_pct, gpu_mem_pct)),
    );
    Value::Object(payload)
}

async fn sample_cpu_percent() -> Option<f64> {
    let first = lattice_sys::cpu_ticks()?;
    for _ in 0..3 {
        tokio::time::sleep(CPU_SAMPLE_WINDOW).await;
        if let Some(percent) = lattice_sys::cpu_ticks()?.busy_percent_since(&first) {
            return Some(percent);
        }
    }
    None
}

pub fn host_capacity_readiness(cpu_pct: f64, ram_pct: f64, gpu_mem_pct: f64) -> &'static str {
    let load = cpu_pct.max(ram_pct).max(gpu_mem_pct);
    if load <= SYSINFO_READINESS_ROOMY_MAX {
        "roomy"
    } else if load <= SYSINFO_READINESS_TIGHT_MAX {
        "tight"
    } else {
        "low"
    }
}
