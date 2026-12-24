//! A host that answers from memory, and the rogue pack with a real process around it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use protocol::checksum::Checksum;
use protocol::client::{PluginHost, Settings};
use protocol::daemon::Component;
use protocol::host::Host;
use protocol::manifest::Manifest;
use protocol::types::{
    Blob, BlobId, Completion, CompletionRequest, GraphNode, HttpRequest, HttpResponse, LogLevel,
    PackError, PackResult, Request, StoreEntry, StoreOp, Subgraph, TrustLabel,
};
use serde_json::{json, Value};

pub type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub const KEY: [u8; 32] = [7; 32];
const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Default)]
pub struct Application {
    pub cancelled: AtomicBool,
    pub asked: AtomicUsize,
    /// How long the application takes for a web request.
    pub slow: Duration,
}

fn nothing<T>() -> PackResult<T> {
    Err(PackError::denied("not in this test"))
}

impl Host for Application {
    fn blob_read(&self, _: BlobId, _: u64, _: u32) -> PackResult<Vec<u8>> {
        nothing()
    }
    fn graph_search(&self, _: &str, _: &[String], _: u32) -> PackResult<Vec<GraphNode>> {
        nothing()
    }
    fn graph_node(&self, _: &str) -> PackResult<GraphNode> {
        nothing()
    }
    fn graph_neighbors(&self, _: &str, _: &[String], _: u32) -> PackResult<Subgraph> {
        nothing()
    }
    fn document_open(&self, _: &str, _: &str) -> PackResult<Blob> {
        nothing()
    }
    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(self.slow);
        Ok(HttpResponse {
            status: 200,
            url: request.url.clone(),
            headers: Vec::new(),
            body: protocol::types::Bytes(Vec::new()),
            label: TrustLabel::user_direct(),
        })
    }
    fn store_get(&self, _: &str) -> PackResult<Option<StoreEntry>> {
        nothing()
    }
    fn store_scan(&self, _: &str, _: Option<&str>, _: u32) -> PackResult<Vec<StoreEntry>> {
        nothing()
    }
    fn store_apply(&self, _: &[StoreOp]) -> PackResult<u64> {
        nothing()
    }
    fn model_complete(&self, _: &CompletionRequest) -> PackResult<Completion> {
        nothing()
    }
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    fn progress(&self, _: u32, _: &str) {}
    fn log(&self, _: LogLevel, _: &str) {}
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// The rogue pack's manifest after a change.
pub fn rogue(change: impl Fn(&mut Value)) -> Checked<Manifest> {
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(fixture("rogue.json"))?)?;
    change(&mut manifest);
    Ok(Manifest::parse(manifest.to_string().as_bytes()).map_err(|error| error.message)?)
}

pub fn component(path: PathBuf) -> Checked<Component> {
    let sha256 = Checksum::of(&std::fs::read(&path)?).to_string();
    Ok(Component { path, sha256 })
}

pub fn request(action: &str) -> Request {
    Request {
        action: action.into(),
        input: json!({}),
        blobs: Vec::new(),
        locale: "en".into(),
        now_ms: 0,
        utc_offset_minutes: 0,
        seed: 1,
        label: TrustLabel::user_direct(),
    }
}

pub fn settings(cache: &Path) -> Settings {
    Settings::new(
        env!("CARGO_BIN_EXE_lattice-pluginhostd").into(),
        cache.join("compiled"),
        KEY,
        16 * GIB,
    )
}

pub fn host(cache: &Path) -> PluginHost {
    PluginHost::new(settings(cache))
}
