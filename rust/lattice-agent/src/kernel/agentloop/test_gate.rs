//! Keeps only tests that notice a defect.
//!
//! A test the run writes is tried on the code it is about before it is saved. One that passes
//! whatever is broken is refused. One that cannot be judged yet, because its code is written
//! later, is judged again before the run ends, and a person looks at what stays undecided.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::gates::Call;
use super::{RunRequest, Runtime};
use crate::kernel::policy::risk_level;
use crate::kernel::state::{AgentRunContext, AgentState};
use crate::tools::bench::{is_test_path, TestProof, Unproven};
use crate::tools::safe_io::{safe_read_bytes, safe_remove_file, safe_write_bytes};
use crate::tools::sandbox::{Workspace, MAX_FILE_BYTES};
use lattice_base::pystr::is_truthy;

const NAMED: usize = 5;

/// A test file that the run wrote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckedTest {
    pub path: String,
    #[serde(flatten)]
    pub proof: TestProof,
    /// What the file held before the run, to put back if the test turns out to check nothing.
    #[serde(default)]
    pub before: Option<String>,
}

impl CheckedTest {
    /// Whether it was written, tried and taken away again.
    pub fn is_gone(&self) -> bool {
        self.before.is_none() && matches!(self.proof, TestProof::Weak { .. })
    }

    /// What the caller of the run is told about it.
    pub fn public(&self) -> Value {
        let mut value = json!(self.proof);
        value["path"] = json!(self.path);
        value
    }
}

pub(in crate::kernel::agentloop) enum Checked {
    /// Not a test, or nothing here can run one.
    Other,
    Test(CheckedTest),
    Refused,
}

fn read(workspace: &Workspace, path: &str) -> Option<String> {
    let target = workspace.resolve(path).ok()?;
    if !target.is_file() {
        return None;
    }
    let bytes = safe_read_bytes(workspace, &target, MAX_FILE_BYTES).ok()?;
    String::from_utf8(bytes).ok()
}

/// What the file would hold after the call, or nothing when the tool will refuse it anyway.
fn intended(name: &str, args: &Map<String, Value>, before: Option<&str>) -> Option<String> {
    let given = |key: &str| args.get(key).and_then(Value::as_str);
    if name == "write_file" {
        let (path, content) = (given("path")?, given("content")?);
        return Some(lattice_text::sanitize::sanitize_write_content(path, content, "").0);
    }
    let (before, old, new) = (before?, given("old_string")?, given("new_string")?);
    let all = args.get("replace_all").is_some_and(is_truthy);
    match before.matches(old).count() {
        _ if old.is_empty() => None,
        0 => None,
        1 => Some(before.replacen(old, new, 1)),
        _ => all.then(|| before.replace(old, new)),
    }
}

fn named(items: &[String]) -> String {
    let mut text = items
        .iter()
        .take(NAMED)
        .map(|item| format!("'{item}'"))
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > NAMED {
        text.push_str(" …");
    }
    text
}

fn useless(path: &str, cases: &[String], defects: usize) -> String {
    format!(
        "WEAK_TEST: {path} was not kept. {} passed although {defects} different defects were put \
into the code, one at a time, so they check nothing. Import the real code and compare its results \
with exact expected values, then write the whole file again.",
        named(cases)
    )
}

impl Runtime {
    async fn prove(&self, path: &str, content: &str) -> Option<TestProof> {
        let bench = self.deps.native.bench()?;
        match bench.prove(&self.deps.workspace, path, content).await {
            Ok(proof) => Some(proof),
            Err(error) => {
                tracing::warn!("a test could not be tried: {}", error.message);
                Some(TestProof::Unproven {
                    reason: Unproven::NoSandbox,
                })
            }
        }
    }

    /// Tries the test that `call` would save, and refuses one that checks nothing.
    pub(in crate::kernel::agentloop) async fn check_test(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
        call: Call<'_>,
    ) -> Checked {
        let path = call.args.get("path").and_then(Value::as_str);
        let Some(path) = path
            .filter(|path| matches!(call.name, "write_file" | "edit_file") && is_test_path(path))
        else {
            return Checked::Other;
        };
        if self.deps.native.bench().is_none() {
            return Checked::Other;
        }
        let before = read(&self.deps.workspace, path);
        let Some(content) = intended(call.name, call.args, before.as_deref()) else {
            return Checked::Other;
        };
        self.emit_step("execute", "test_check", &[("path", json!(path))]);
        let Some(proof) = self.prove(path, &content).await else {
            return Checked::Other;
        };
        self.emit_step(
            "execute",
            "test_checked",
            &[("path", json!(path)), ("test_proof", json!(proof))],
        );
        let TestProof::Weak { cases, defects } = &proof else {
            return Checked::Test(CheckedTest {
                path: path.to_string(),
                proof,
                before,
            });
        };
        let risk = risk_level(call.policy);
        ctx.trace
            .tool("execute", call.name, "blocked_weak_test", Some(risk));
        ctx.transcript.push(json!({
            "state": AgentState::Executing.as_str(),
            "action": call.name, "thoughts": call.thoughts,
            "args": {"path": path},
            "risk": risk, "governance": call.policy,
            "test_proof": proof,
            "error": useless(path, cases, *defects),
        }));
        self.emit_step(
            "execute",
            "blocked",
            &[("action", json!(call.name)), ("reason", json!("weak_test"))],
        );
        self.audit_weak(req, path, &proof);
        if !ctx.tests.iter().any(|known| known.path == path) {
            ctx.tests.push(CheckedTest {
                path: path.to_string(),
                proof,
                before,
            });
        }
        Checked::Refused
    }

    fn audit_weak(&mut self, req: &RunRequest, path: &str, proof: &TestProof) {
        self.audit(
            "agent_weak_test_rejected",
            &[
                ("user_email", json!(req.user_email)),
                ("path", json!(path)),
                ("proof", json!(proof)),
            ],
        );
    }

    /// Remembers a test once it was saved, so that the end of the run can come back to it.
    pub(in crate::kernel::agentloop) fn note_test(ctx: &mut AgentRunContext, test: CheckedTest) {
        let Some(step) = ctx.transcript.last_mut() else {
            return;
        };
        step["test_proof"] = json!(test.proof);
        if step["result"]["path"].is_null() {
            return;
        }
        match ctx.tests.iter_mut().find(|known| known.path == test.path) {
            Some(known) => known.proof = test.proof,
            None => ctx.tests.push(test),
        }
    }

    /// The same as a dispatch, for a write that no person reviews.
    pub(super) async fn dispatch_checked(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
        call: Call<'_>,
    ) {
        let checked = self.check_test(ctx, req, call).await;
        if matches!(checked, Checked::Refused) {
            return;
        }
        self.dispatch_step(ctx, req, call).await;
        if let Checked::Test(test) = checked {
            Self::note_test(ctx, test);
        }
    }

    /// Judges again what could not be judged when it was written. Answers whether the run has to
    /// go on, or stop, because a test was dropped.
    pub(super) async fn drop_weak_tests(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
    ) -> bool {
        let mut dropped = Vec::new();
        for index in 0..ctx.tests.len() {
            let test = ctx.tests[index].clone();
            if !matches!(test.proof, TestProof::Unproven { .. }) {
                continue;
            }
            let Some(content) = read(&self.deps.workspace, &test.path) else {
                continue;
            };
            let Some(proof) = self.prove(&test.path, &content).await else {
                continue;
            };
            if let TestProof::Weak { cases, defects } = &proof {
                let correction = useless(&test.path, cases, *defects);
                match self.put_back(&test) {
                    Ok(()) => dropped.push((test.path.clone(), correction)),
                    Err(error) => {
                        tracing::error!("a useless test was not removed: {}", error.message);
                    }
                }
                self.audit_weak(req, &test.path, &proof);
            }
            ctx.tests[index].proof = proof;
        }
        if dropped.is_empty() {
            return false;
        }
        let (paths, corrections): (Vec<String>, Vec<String>) = dropped.into_iter().unzip();
        ctx.trace
            .decision("verify", "weak_tests_dropped", &[("paths", json!(paths))]);
        ctx.corrections = corrections.iter().map(|text| json!(text)).collect();
        if ctx.retry_count >= req.max_retry {
            let note = super::localized_with(
                "agent.tests_dropped",
                &req.language_hint,
                &[("files", &named(&paths))],
            );
            ctx.transcript.push(json!({
                "state": AgentState::Verifying.as_str(),
                "dropped_tests": paths,
            }));
            ctx.final_message = super::undo::joined(&ctx.final_message, &note);
            ctx.state = AgentState::NeedsReview;
            return true;
        }
        ctx.retry_count += 1;
        ctx.trace.retry("verify", ctx.retry_count);
        ctx.transcript.push(json!({
            "state": AgentState::Executing.as_str(),
            "retry_attempt": ctx.retry_count,
            "dropped_tests": paths,
            "corrections": ctx.corrections,
        }));
        ctx.state = AgentState::Executing;
        true
    }

    fn put_back(&self, test: &CheckedTest) -> Result<(), crate::tools::sandbox::ToolError> {
        let workspace = &self.deps.workspace;
        let target = workspace.resolve(&test.path)?;
        match &test.before {
            Some(text) => safe_write_bytes(workspace, &target, text.as_bytes()).map(|_| ()),
            None => safe_remove_file(workspace, &target),
        }
    }

    /// Leaves a finished run to a person when one of its tests was never judged, or was refused
    /// and not written again.
    pub(super) fn hold_unproven_tests(&self, ctx: &mut AgentRunContext, req: &RunRequest) {
        if ctx.state != AgentState::Done {
            return;
        }
        let (mut open, mut refused) = (Vec::new(), Vec::new());
        for test in &ctx.tests {
            match test.proof {
                TestProof::Proven { .. } => {}
                TestProof::Weak { .. } => refused.push(test.path.clone()),
                TestProof::Unproven { .. } => open.push(test.path.clone()),
            }
        }
        if open.is_empty() && refused.is_empty() {
            return;
        }
        ctx.trace.decision(
            "verify",
            "needs_review_unproven_tests",
            &[("unproven", json!(open)), ("refused", json!(refused))],
        );
        for (key, files) in [
            ("agent.tests_dropped", refused),
            ("agent.tests_unproven", open),
        ] {
            if !files.is_empty() {
                let files = named(&files);
                let note = super::localized_with(key, &req.language_hint, &[("files", &files)]);
                ctx.final_message = super::undo::joined(&ctx.final_message, &note);
            }
        }
        ctx.state = AgentState::NeedsReview;
    }
}
