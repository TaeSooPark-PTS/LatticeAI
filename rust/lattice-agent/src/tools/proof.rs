//! The proof that a changing call leaves in the audit chain, see [`lattice_auth::step_proof`].
//!
//! A run opens one [`Grounds`] and every call it makes adds to it. A call outside a run gets one
//! of its own, so no call that changes something goes without.

use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

use lattice_auth::step_proof::{digest, Observed, Outcome, RunProof, StepClaim, StepEnd};
use lattice_base::runtime::lock;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::host::{CallScope, HookSink, NativeCall};
use super::sandbox::ToolError;

const ABSENT: &str = "absent";
const FOLDER: &str = "folder";
const DIRECT: &str = "direct_call";

tokio::task_local! {
    static RUN: Arc<Grounds>;
}

/// The proof of one run and what its next step rests on.
#[derive(Debug)]
pub struct Grounds {
    proof: RunProof,
    next: Mutex<(String, Option<String>)>,
}

impl Grounds {
    /// Opens the proof of a run. Without a name it gets a random one.
    pub fn open(run_id: Option<String>) -> Result<Arc<Self>, ToolError> {
        let run_id = match run_id {
            Some(id) => id,
            None => {
                let token = crate::kernel::runs::token_urlsafe(12)
                    .map_err(|error| ToolError::tool(error.to_string()))?;
                format!("run-{token}")
            }
        };
        Ok(Arc::new(Self {
            proof: RunProof::new(run_id),
            next: Mutex::new((DIRECT.into(), None)),
        }))
    }

    /// Whether it is not on record how the last step ended.
    pub fn is_open(&self) -> bool {
        self.proof.is_open()
    }

    /// The name of the run and how many of its steps are recorded, or nothing if none is.
    pub fn summary(&self) -> Option<Value> {
        let steps = self.proof.steps();
        (steps > 0).then(|| json!({"run_id": self.proof.run_id(), "steps": steps}))
    }
}

/// Runs `work` so that each changing call in it adds to `grounds`.
pub async fn with_grounds<F: Future>(grounds: Arc<Grounds>, work: F) -> F::Output {
    RUN.scope(grounds, work).await
}

/// Notes who allowed the next step of this run, and the request and steps it follows from.
pub fn rest_on(approval: &str, request: &str, steps: &[Value]) {
    let _ = RUN.try_with(|grounds| {
        let evidence = digest(&json!({"request": request, "steps": steps}));
        *lock(&grounds.next) = (approval.to_string(), Some(evidence));
    });
}

/// What a native call acts on.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub tool: &'a str,
    pub file: Option<&'a PathBuf>,
    pub root: &'a Path,
    pub args: &'a Map<String, Value>,
}

fn state_of(path: &Path) -> Option<String> {
    let Ok(found) = std::fs::metadata(path) else {
        return Some(ABSENT.into());
    };
    if found.is_dir() {
        return Some(FOLDER.into());
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut part = vec![0; 1 << 16];
    loop {
        match file.read(&mut part).ok()? {
            0 => return Some(hex(&hasher.finalize())),
            read => hasher.update(&part[..read]),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Target<'_> {
    /// The state of the file, or of the desktop, that the call acts on.
    pub async fn observe(&self, desktop: Option<Value>) -> Observed {
        if let Some(desktop) = desktop {
            return Observed {
                subject: desktop
                    .get("app")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                state: Some(digest(&desktop)),
            };
        }
        let Some(file) = self.file.cloned() else {
            return Observed::default();
        };
        let named = file.strip_prefix(self.root).unwrap_or(&file);
        let subject = Some(named.to_string_lossy().into_owned());
        let state = tokio::task::spawn_blocking(move || state_of(&file)).await;
        Observed {
            subject,
            state: state.ok().flatten(),
        }
    }

    /// Whether a call that reported success left what it was for.
    fn holds(&self, before: &Observed, after: &Observed) -> Option<bool> {
        let left = after.state.as_deref()?;
        match self.tool {
            "write_file" => {
                let path = self.args.get("path")?.as_str()?;
                let content = self.args.get("content")?.as_str()?;
                let (written, _) =
                    lattice_text::sanitize::sanitize_write_content(path, content, "");
                Some(left == hex(&Sha256::digest(written.as_bytes())))
            }
            "edit_file" => Some(left != ABSENT && after.state != before.state),
            "local_write" => Some(left != ABSENT && left != FOLDER),
            "create_web_project" => Some(left != ABSENT),
            _ => None,
        }
    }
}

/// A call that is in the chain as started.
#[derive(Debug)]
pub struct Recorded {
    hooks: Arc<dyn HookSink>,
    grounds: Arc<Grounds>,
    scope: CallScope,
    before: Observed,
}

/// Records that `call` is about to run. On an error it must not run.
pub async fn begin(
    hooks: &Arc<dyn HookSink>,
    tier: &'static str,
    call: NativeCall<'_>,
    before: Observed,
) -> Result<Recorded, ToolError> {
    let grounds = match RUN.try_with(Arc::clone) {
        Ok(grounds) => grounds,
        Err(_) => Grounds::open(None)?,
    };
    let (approval, evidence_hash) = lock(&grounds.next).clone();
    let claim = StepClaim {
        tool: call.tool.to_string(),
        tier,
        origin: call.origin,
        approval,
        policy: json!(call.policy),
        args_hash: digest(&Value::Object(call.args.clone())),
        evidence_hash,
        before: before.clone(),
    };
    let recorded = Recorded {
        hooks: Arc::clone(hooks),
        grounds,
        scope: call.scope.clone(),
        before,
    };
    let (hooks, grounds) = (Arc::clone(&recorded.hooks), Arc::clone(&recorded.grounds));
    let scope = recorded.scope.clone();
    tokio::task::spawn_blocking(move || hooks.record_before(&grounds.proof, &claim, &scope))
        .await
        .unwrap_or_else(|error| Err(format!("the audit record was not written: {error}")))
        .map_err(|error| ToolError::tool(format!("'{}' was not run: {error}", call.tool)))?;
    Ok(recorded)
}

impl Recorded {
    /// Records how the call ended. A result that is not really there becomes an error, and so
    /// does one that could not be recorded.
    pub async fn end(
        self,
        target: &Target<'_>,
        outcome: Result<Value, ToolError>,
        after: Observed,
    ) -> Result<Value, ToolError> {
        let holds = match &outcome {
            Ok(_) => target.holds(&self.before, &after),
            Err(_) => None,
        };
        let end = StepEnd {
            outcome: match &outcome {
                Ok(_) if holds != Some(false) => Outcome::Done,
                _ => Outcome::Failed,
            },
            result_hash: Some(match &outcome {
                Ok(result) => digest(result),
                Err(error) => digest(&json!({"error": error.message})),
            }),
            after,
            holds,
        };
        let Self {
            hooks,
            grounds,
            scope,
            ..
        } = self;
        tokio::task::spawn_blocking(move || hooks.record_after(&grounds.proof, &end, &scope))
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
            .map_err(|error| {
                ToolError::tool(format!(
                    "'{}' ran, but how it ended could not be recorded: {error}",
                    target.tool
                ))
            })?;
        if holds == Some(false) {
            return Err(ToolError::tool(format!(
                "'{}' reported success, but its result is not there.",
                target.tool
            )));
        }
        outcome
    }
}
