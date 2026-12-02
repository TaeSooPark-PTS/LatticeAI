use lattice_harness_api::code::{ExecRequest, ExecResult, SandboxExecutor, SandboxProfile};
use lattice_harness_api::sandbox::{SandboxIsolation, SandboxViolation};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

pub const SANDBOX_ACTION: &str = "sandbox_exec";

pub struct GovernedSandbox<E: SandboxExecutor> {
    inner: E,
}

impl<E: SandboxExecutor> GovernedSandbox<E> {
    pub fn new(inner: E) -> Self {
        Self { inner }
    }

    pub fn inner(&self) -> &E {
        &self.inner
    }

    pub fn preflight(&self, profile: &SandboxProfile) -> HarnessResult<SandboxIsolation> {
        let plan = self.inner.isolation(profile);
        let unmet = plan.unmet();
        if unmet.is_empty() {
            return Ok(plan);
        }
        Err(HarnessError::denied(
            SANDBOX_ACTION,
            format!(
                "{} sandbox cannot enforce {} isolation on this host; refusing to run unsandboxed",
                plan.backend.slug(),
                unmet.join(", ")
            ),
        ))
    }
}

pub fn reconcile(plan: &SandboxIsolation, mut result: ExecResult) -> ExecResult {
    if result.isolation == SandboxIsolation::default() {
        result.isolation = plan.clone();
    }
    for layer in result.isolation.downgrades_from(plan) {
        let entry = format!("isolation_downgraded:{layer}");
        if !result.sandbox_violations.contains(&entry) {
            result.sandbox_violations.push(entry);
        }
    }
    if result.timed_out
        && !result
            .sandbox_violations
            .iter()
            .any(|v| v == "wall_time_exceeded")
    {
        result
            .sandbox_violations
            .push("wall_time_exceeded".to_string());
    }
    if result.memory_exceeded
        && !result
            .sandbox_violations
            .iter()
            .any(|v| v == "memory_exceeded")
    {
        result
            .sandbox_violations
            .push("memory_exceeded".to_string());
    }
    result.diagnostics = SandboxViolation::classify_all(&result.sandbox_violations);
    result
}

impl<E: SandboxExecutor> SandboxExecutor for GovernedSandbox<E> {
    fn isolation(&self, profile: &SandboxProfile) -> SandboxIsolation {
        self.inner.isolation(profile)
    }

    fn execute<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>> {
        Box::pin(async move {
            let plan = self.preflight(&request.profile)?;
            let result = self.inner.execute(request).await?;
            Ok(reconcile(&plan, result))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::ids::RunId;
    use lattice_harness_api::sandbox::{IsolationLevel, SandboxBackend, ViolationKind};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Fake {
        plan: SandboxIsolation,
        reported: SandboxIsolation,
        runs: Arc<AtomicUsize>,
        timed_out: bool,
    }

    impl SandboxExecutor for Fake {
        fn isolation(&self, _profile: &SandboxProfile) -> SandboxIsolation {
            self.plan.clone()
        }

        fn execute<'a>(
            &'a self,
            _request: ExecRequest,
        ) -> BoxFuture<'a, HarnessResult<ExecResult>> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            let isolation = self.reported.clone();
            let timed_out = self.timed_out;
            Box::pin(async move {
                Ok(ExecResult {
                    exit_code: if timed_out { -1 } else { 0 },
                    signal: None,
                    stdout: "ok".into(),
                    stderr: String::new(),
                    stdout_handle: None,
                    stderr_handle: None,
                    timed_out,
                    memory_exceeded: false,
                    wall_ms: 1,
                    failure: None,
                    sandbox_violations: vec!["deny(1) file-write-create /etc/x".into()],
                    isolation,
                    diagnostics: Vec::new(),
                })
            })
        }
    }

    fn full(backend: SandboxBackend) -> SandboxIsolation {
        SandboxIsolation {
            backend,
            filesystem: IsolationLevel::Enforced,
            network: IsolationLevel::Enforced,
            syscall_filter: IsolationLevel::Enforced,
            process_limits: IsolationLevel::Enforced,
            app_container: IsolationLevel::NotApplicable,
        }
    }

    fn request() -> ExecRequest {
        ExecRequest {
            run_id: RunId::new("run-gov"),
            program: "/bin/true".into(),
            args: Vec::new(),
            cwd: "/work".into(),
            stdin: None,
            profile: SandboxProfile::workspace_default("/work"),
        }
    }

    fn fake(plan: SandboxIsolation, reported: SandboxIsolation) -> (Fake, Arc<AtomicUsize>) {
        let runs = Arc::new(AtomicUsize::new(0));
        (
            Fake {
                plan,
                reported,
                runs: Arc::clone(&runs),
                timed_out: false,
            },
            runs,
        )
    }

    #[tokio::test]
    async fn unenforceable_isolation_is_refused_before_launch() {
        let mut plan = full(SandboxBackend::LinuxBwrap);
        plan.network = IsolationLevel::Unverified;
        let (inner, runs) = fake(plan.clone(), plan);
        let governed = GovernedSandbox::new(inner);
        let error = governed.execute(request()).await.expect_err("refused");
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        match &error {
            HarnessError::PolicyDenied { action, reason } => {
                assert_eq!(action, SANDBOX_ACTION);
                assert!(reason.contains("linux-bwrap"));
                assert!(reason.contains("network"));
            }
            other => panic!("unexpected {other:?}"),
        }
        let actionable = lattice_harness_api::ActionableError::from_harness(&error);
        assert_eq!(
            actionable.code,
            lattice_harness_api::ActionCode::SandboxDenied
        );
    }

    #[tokio::test]
    async fn enforced_runs_carry_isolation_and_classified_diagnostics() {
        let plan = full(SandboxBackend::LinuxBwrap);
        let (inner, runs) = fake(plan.clone(), SandboxIsolation::default());
        let governed = GovernedSandbox::new(inner);
        assert_eq!(governed.isolation(&request().profile), plan);
        let result = governed.execute(request()).await.expect("ran");
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(result.isolation, plan);
        assert_eq!(result.diagnostics.len(), 1);
        assert_eq!(result.diagnostics[0].kind, ViolationKind::Filesystem);
        assert!(governed.inner().runs.load(Ordering::SeqCst) == 1);
    }

    #[tokio::test]
    async fn downgraded_layers_and_timeouts_become_violations() {
        let plan = full(SandboxBackend::LinuxBwrap);
        let mut reported = plan.clone();
        reported.syscall_filter = IsolationLevel::Unverified;
        let (mut inner, _) = fake(plan, reported);
        inner.timed_out = true;
        let result = GovernedSandbox::new(inner)
            .execute(request())
            .await
            .expect("ran");
        assert!(result
            .sandbox_violations
            .contains(&"isolation_downgraded:syscall_filter".to_string()));
        let kinds: Vec<ViolationKind> = result.diagnostics.iter().map(|d| d.kind).collect();
        assert!(kinds.contains(&ViolationKind::Isolation));
        assert!(kinds.contains(&ViolationKind::WallTime));
    }

    #[test]
    fn reconcile_marks_memory_once() {
        let plan = full(SandboxBackend::MacosSeatbelt);
        let result = ExecResult {
            exit_code: 137,
            signal: Some(9),
            stdout: String::new(),
            stderr: String::new(),
            stdout_handle: None,
            stderr_handle: None,
            timed_out: false,
            memory_exceeded: true,
            wall_ms: 5,
            failure: None,
            sandbox_violations: vec!["memory_exceeded".into()],
            isolation: plan.clone(),
            diagnostics: Vec::new(),
        };
        let reconciled = reconcile(&plan, result);
        assert_eq!(
            reconciled
                .sandbox_violations
                .iter()
                .filter(|v| *v == "memory_exceeded")
                .count(),
            1
        );
        assert_eq!(reconciled.diagnostics[0].kind, ViolationKind::Memory);
    }
}
