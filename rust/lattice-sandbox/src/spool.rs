use std::path::PathBuf;

use lattice_harness_api::ids::{HandleId, RunId, ToolCallId};
use lattice_harness_api::tool::{OutputHandle, OutputSpool};
use lattice_harness_api::{BoxFuture, HarnessResult};

use crate::config::SandboxConfig;
use crate::fsutil::{
    atomic_write, blocking, ensure_private_dir, safe_component, sha256_hex, unique_suffix,
};

#[derive(Debug, Clone)]
pub struct FileSpool {
    dir: PathBuf,
}

impl FileSpool {
    pub fn new(config: &SandboxConfig) -> Self {
        Self {
            dir: config.spool_dir(),
        }
    }

    pub fn persist_sync(
        &self,
        run_id: &RunId,
        call_id: &ToolCallId,
        content: &str,
    ) -> HarnessResult<OutputHandle> {
        let run = safe_component("run id", run_id.as_str())?;
        let call = safe_component("tool call id", call_id.as_str())?;
        ensure_private_dir(&self.dir)?;
        let run_dir = self.dir.join(run);
        ensure_private_dir(&run_dir)?;
        let name = format!("{call}-{}.txt", unique_suffix());
        let path = run_dir.join(&name);
        atomic_write(&path, content.as_bytes(), 0o600)?;
        Ok(OutputHandle {
            id: HandleId::new(format!("{run}/{name}")),
            path: path.to_string_lossy().into_owned(),
            bytes: content.len() as u64,
            sha256: sha256_hex(content.as_bytes()),
            media_type: "text/plain".to_string(),
        })
    }
}

impl OutputSpool for FileSpool {
    fn persist<'a>(
        &'a self,
        run_id: &'a RunId,
        call_id: &'a ToolCallId,
        content: &'a str,
    ) -> BoxFuture<'a, HarnessResult<OutputHandle>> {
        let spool = self.clone();
        let run_id = run_id.clone();
        let call_id = call_id.clone();
        let content = content.to_string();
        Box::pin(
            async move { blocking(move || spool.persist_sync(&run_id, &call_id, &content)).await },
        )
    }
}
