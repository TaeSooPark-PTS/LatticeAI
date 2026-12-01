use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use lattice_harness::runtime::lock;
use lattice_harness_api::{HarnessError, HarnessResult};
use tokio::io::{duplex, DuplexStream};
use tokio::sync::mpsc;

const BACKLOG: usize = 32;
const STREAM_BUFFER: usize = 64 * 1024;

pub(crate) type Stream = DuplexStream;
type Endpoints = BTreeMap<PathBuf, mpsc::Sender<Stream>>;

fn endpoints() -> &'static Mutex<Endpoints> {
    static ENDPOINTS: OnceLock<Mutex<Endpoints>> = OnceLock::new();
    ENDPOINTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub(crate) async fn connect(path: &Path) -> io::Result<Stream> {
    let sender = lock(endpoints())
        .get(path)
        .cloned()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no process-local endpoint"))?;
    let (client, server) = duplex(STREAM_BUFFER);
    sender
        .send(server)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::ConnectionRefused, "endpoint closed"))?;
    Ok(client)
}

pub(crate) fn credentials(_stream: &Stream) -> io::Result<(u32, u32)> {
    let process = std::process::id();
    Ok((process, process))
}

pub(crate) struct Listener {
    path: PathBuf,
    incoming: mpsc::Receiver<Stream>,
}

impl Listener {
    pub(crate) fn bind(path: &Path, _own_uid: u32) -> HarnessResult<Self> {
        let mut registry = lock(endpoints());
        if registry.contains_key(path) {
            return Err(HarnessError::invalid(format!(
                "{} is already served by a live role",
                path.display()
            )));
        }
        let (sender, incoming) = mpsc::channel(BACKLOG);
        registry.insert(path.to_path_buf(), sender);
        Ok(Self {
            path: path.to_path_buf(),
            incoming,
        })
    }

    pub(crate) async fn accept(&mut self) -> io::Result<Stream> {
        self.incoming
            .recv()
            .await
            .ok_or_else(|| io::Error::new(io::ErrorKind::ConnectionAborted, "endpoint closed"))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        lock(endpoints()).remove(&self.path);
    }
}
