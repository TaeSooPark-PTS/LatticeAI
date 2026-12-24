use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

pub const LOG_CAP_BYTES: u64 = 8 * 1024 * 1024;
pub const TAIL_BYTES: usize = 64 * 1024;
const TRUNCATED: &[u8] =
    b"\n[lattice: engine log reached its size cap; further output discarded]\n";

struct Sink {
    file: Option<tokio::fs::File>,
    written: u64,
    cap: u64,
    truncated: bool,
    tail: VecDeque<u8>,
}

impl Sink {
    async fn push(&mut self, chunk: &[u8]) {
        for byte in chunk {
            if self.tail.len() == TAIL_BYTES {
                self.tail.pop_front();
            }
            self.tail.push_back(*byte);
        }
        let Some(file) = self.file.as_mut() else {
            return;
        };
        if self.truncated {
            return;
        }
        let room = self.cap.saturating_sub(self.written);
        let take = usize::try_from(room).unwrap_or(usize::MAX).min(chunk.len());
        if file.write_all(&chunk[..take]).await.is_err() {
            self.truncated = true;
            return;
        }
        self.written += take as u64;
        if take < chunk.len() {
            self.truncated = true;
            let _ = file.write_all(TRUNCATED).await;
        }
        let _ = file.flush().await;
    }
}

#[derive(Clone)]
pub struct EngineLog {
    path: PathBuf,
    sink: Arc<Mutex<Sink>>,
}

impl EngineLog {
    pub async fn create(path: &Path, cap: u64) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if tokio::fs::try_exists(path).await.unwrap_or(false) {
            let previous = path.with_extension("log.1");
            tokio::fs::rename(path, &previous).await?;
        }
        let file = tokio::fs::File::create(path).await?;
        Ok(Self::with_sink(path.to_path_buf(), Some(file), cap))
    }

    pub fn memory() -> Self {
        Self::with_sink(PathBuf::new(), None, 0)
    }

    fn with_sink(path: PathBuf, file: Option<tokio::fs::File>, cap: u64) -> Self {
        Self {
            path,
            sink: Arc::new(Mutex::new(Sink {
                file,
                written: 0,
                cap,
                truncated: false,
                tail: VecDeque::with_capacity(TAIL_BYTES),
            })),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn file_path(&self) -> Option<&Path> {
        (!self.path.as_os_str().is_empty()).then_some(self.path.as_path())
    }

    pub async fn tail_excerpt(&self, max_bytes: usize) -> String {
        let sink = self.sink.lock().await;
        let skip = sink.tail.len().saturating_sub(max_bytes);
        let bytes: Vec<u8> = sink.tail.iter().skip(skip).copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    pub fn drain<R>(&self, mut reader: R) -> tokio::task::JoinHandle<()>
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let sink = Arc::clone(&self.sink);
        lattice_base::resource::tasks::spawn_service(
            "engine.llama_log",
            lattice_base::resource::WorkClass::Background,
            async move {
                let mut buffer = vec![0u8; 16 * 1024];
                while let Ok(read) = reader.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    sink.lock().await.push(&buffer[..read]).await;
                }
            },
        )
    }

    pub async fn tail(&self) -> String {
        let sink = self.sink.lock().await;
        let bytes: Vec<u8> = sink.tail.iter().copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    pub async fn written(&self) -> (u64, bool) {
        let sink = self.sink.lock().await;
        (sink.written, sink.truncated)
    }
}
