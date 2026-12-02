use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lattice_harness_api::code::ExecRequest;
use lattice_harness_api::ids::{RunId, ToolCallId};
use lattice_harness_api::tool::{OutputHandle, OutputSpool};
use lattice_harness_api::HarnessResult;
#[cfg(any(unix, test))]
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Debug, Default)]
pub(crate) struct Captured {
    pub kept: Vec<u8>,
    pub total: u64,
}

impl Captured {
    pub(crate) fn push(&mut self, chunk: &[u8], ceiling: u64) {
        self.total += chunk.len() as u64;
        let room = ceiling.saturating_sub(self.kept.len() as u64) as usize;
        self.kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
}

#[cfg(any(unix, test))]
pub(crate) async fn drain<R: AsyncRead + Unpin>(mut reader: R, ceiling: u64) -> Captured {
    let mut captured = Captured::default();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => return captured,
            Ok(read) => captured.push(&buffer[..read], ceiling),
        }
    }
}

const MEMORY_MARKERS: &[&str] = &[
    "Cannot allocate memory",
    "MemoryError",
    "out of memory",
    "memory allocation of",
    "JavaScript heap out of memory",
    "std::bad_alloc",
    "Not enough memory",
];

pub(crate) fn memory_exceeded(stderr: &str) -> bool {
    MEMORY_MARKERS.iter().any(|marker| stderr.contains(marker))
}

fn head(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(crate) fn workspace_root(request: &ExecRequest, cwd: &Path) -> String {
    request
        .profile
        .write_roots
        .first()
        .and_then(|root| Path::new(root).canonicalize().ok())
        .unwrap_or_else(|| cwd.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub(crate) struct StreamSpooler {
    spool: Arc<dyn OutputSpool>,
    sequence: AtomicU64,
}

impl StreamSpooler {
    pub(crate) fn new(spool: Arc<dyn OutputSpool>) -> Self {
        Self {
            spool,
            sequence: AtomicU64::new(0),
        }
    }

    pub(crate) async fn render(
        &self,
        run_id: &RunId,
        stream: &str,
        captured: Captured,
        cap: u64,
    ) -> HarnessResult<(String, Option<OutputHandle>)> {
        let full = String::from_utf8_lossy(&captured.kept).into_owned();
        if captured.total <= cap {
            return Ok((full, None));
        }
        let mut spooled = full.clone();
        let kept = captured.kept.len() as u64;
        if captured.total > kept {
            spooled.push_str(&format!(
                "\n[{} further bytes dropped beyond the spool ceiling]\n",
                captured.total - kept
            ));
        }
        let call = ToolCallId::new(format!(
            "exec-{}-{stream}",
            self.sequence.fetch_add(1, Ordering::Relaxed)
        ));
        let handle = self.spool.persist(run_id, &call, &spooled).await?;
        let mut shown = head(&full, cap as usize).to_string();
        shown.push_str(&format!(
            "\n[output truncated: {} bytes total; full output spooled as {}]",
            captured.total, handle.id
        ));
        Ok((shown, Some(handle)))
    }

    pub(crate) async fn render_pair(
        &self,
        run_id: &RunId,
        stdout: Captured,
        stderr: Captured,
        cap: u64,
    ) -> HarnessResult<RenderedStreams> {
        let (stdout, stdout_handle) = self.render(run_id, "stdout", stdout, cap).await?;
        let (stderr, stderr_handle) = self.render(run_id, "stderr", stderr, cap).await?;
        Ok(RenderedStreams {
            stdout,
            stderr,
            stdout_handle,
            stderr_handle,
        })
    }
}

pub(crate) struct RenderedStreams {
    pub stdout: String,
    pub stderr: String,
    pub stdout_handle: Option<OutputHandle>,
    pub stderr_handle: Option<OutputHandle>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SandboxConfig;
    use crate::spool::FileSpool;

    #[test]
    fn captured_keeps_up_to_the_ceiling_but_counts_everything() {
        let mut captured = Captured::default();
        captured.push(b"hello", 3);
        captured.push(b"world", 3);
        assert_eq!(captured.kept, b"hel");
        assert_eq!(captured.total, 10);
    }

    #[test]
    fn head_respects_char_boundaries_and_markers_detect_oom() {
        assert_eq!(head("héllo", 2), "h");
        assert_eq!(head("hi", 10), "hi");
        assert!(memory_exceeded("fatal: Cannot allocate memory"));
        assert!(!memory_exceeded("all good"));
    }

    #[tokio::test]
    async fn drain_reads_an_async_stream_to_the_end() {
        let captured = drain(&b"abcdef"[..], 4).await;
        assert_eq!(captured.kept, b"abcd");
        assert_eq!(captured.total, 6);
    }

    #[tokio::test]
    async fn oversized_streams_are_spooled_with_handles() {
        let dir = tempfile::tempdir().expect("dir");
        let spool: Arc<dyn OutputSpool> = Arc::new(FileSpool::new(&SandboxConfig::new(dir.path())));
        let spooler = StreamSpooler::new(spool);
        let run = RunId::new("run-out");
        let mut big = Captured::default();
        big.push(&[b'x'; 64], 48);
        let mut small = Captured::default();
        small.push(b"ok", 48);
        let rendered = spooler
            .render_pair(&run, big, small, 16)
            .await
            .expect("render");
        let handle = rendered.stdout_handle.expect("stdout spooled");
        assert!(rendered.stderr_handle.is_none());
        assert_eq!(rendered.stderr, "ok");
        assert!(rendered.stdout.contains("output truncated: 64 bytes total"));
        let persisted = std::fs::read_to_string(&handle.path).expect("spool file");
        assert!(persisted.contains("16 further bytes dropped"));
    }
}
