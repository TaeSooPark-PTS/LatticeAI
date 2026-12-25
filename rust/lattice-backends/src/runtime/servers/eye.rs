//! The server of the small vision model, next to the one of the chat model.

use std::path::Path;

use super::llama::{compile_for, resolve, Launch, LaunchFailure, READY_TIMEOUT_ENV};
use super::llama_mmproj::{is_projector_failure, MmprojVerdict};
use super::{free_loopback_port, random_key, ready_timeout, Binaries, ServerError, ServerManager};
use crate::runtime::eye::EyeModel;
use crate::runtime::llama_server::LlamaServerPlan;

pub const LABEL: &str = "llamacpp-eye";
/// Room for one picture, what is asked about it and a short answer.
const CONTEXT: u32 = 4_096;

pub struct EyeLaunch {
    pub base_url: String,
    pub key: String,
}

impl ServerManager {
    /// Starts the server for `model`, or nothing when this device has none that can read pictures.
    pub(crate) async fn ensure_eye(
        &self,
        binaries: &Binaries<'_>,
        model: &EyeModel,
    ) -> Result<Option<EyeLaunch>, ServerError> {
        let Some(source) = binaries.llama_server_source() else {
            return Ok(None);
        };
        let binary = resolve(source).await?;
        let cache = self.mmproj_cache();
        let build = binary.facts.build.as_str();
        let refused = cache
            .as_ref()
            .is_some_and(|cache| cache.status(Some(&model.projector), build).blocks_mmproj());
        if refused {
            return Ok(None);
        }
        let mut plan = LlamaServerPlan::from_environment(
            model.weights.clone(),
            LABEL,
            Some(model.projector.clone()),
            0.0,
            free_loopback_port()?,
            &|_: &str| None,
        );
        plan.ctx_tokens = CONTEXT;
        plan.parallel = Some(1);
        plan.lazy_engram_cpu = false;
        let compiled = compile_for(&plan, &binary.features)?;
        if compiled
            .dropped
            .iter()
            .any(|dropped| dropped.option == "mmproj")
        {
            return Ok(None);
        }
        let log = self.engine_log("llama-server-eye.log").await?;
        let key = random_key()?;
        let timeout = ready_timeout((binaries.env)(READY_TIMEOUT_ENV));
        let started = self
            .spawn_llamacpp(
                LABEL,
                Launch {
                    binary: &binary.path,
                    args: &compiled.args,
                    key: &key,
                    port: plan.port,
                },
                &log,
                timeout,
            )
            .await;
        match started {
            Ok(origin) => {
                self.note_projector(&model.projector, build, MmprojVerdict::Compatible, "");
                Ok(Some(EyeLaunch {
                    base_url: format!("{origin}/v1"),
                    key,
                }))
            }
            Err(failure) => {
                self.stop(LABEL).await;
                let LaunchFailure { error, output } = *failure;
                let output = output.unwrap_or_default();
                if is_projector_failure(&output) {
                    let verdict = MmprojVerdict::Incompatible;
                    self.note_projector(&model.projector, build, verdict, &output);
                    return Ok(None);
                }
                Err(error)
            }
        }
    }

    /// Remembers whether this engine build reads the projector, so that a failure is not repeated.
    fn note_projector(&self, projector: &Path, build: &str, verdict: MmprojVerdict, output: &str) {
        if let Some(cache) = self.mmproj_cache() {
            // WHY: without the note the next start only finds out again.
            let _ = cache.record(projector, build, verdict, output);
        }
    }

    /// Ends a server without waiting for it. Tells whether there was one to end.
    pub(crate) fn end_at_once(&self, label: &str) -> bool {
        let Ok(mut processes) = self.processes.try_lock() else {
            return false;
        };
        self.published.withdraw(label);
        processes
            .remove(label)
            .is_some_and(|mut child| child.start_kill().is_ok())
    }
}
