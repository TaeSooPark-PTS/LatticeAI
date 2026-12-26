//! Runs desktop steps through policy, records them and leaves the acting to
//! the control process.

use std::sync::Arc;
use std::time::Instant;

use lattice_control_core::action::DataSource;
use lattice_control_core::layout::{self, LayoutEpoch};
use lattice_control_core::protocol::{ControlPort, ControlStep, ObserveQuery};
use lattice_harness_api::computer::{ComputerStep, ComputerStepReport, KillSwitch};
use lattice_harness_api::eval::TrajectoryEvent;
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, PolicyDecision, PolicyEngine, ProcessRole,
};
use serde_json::Value;

use crate::runtime::TrajectoryRecorder;

/// On whose behalf a step runs and where its text comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActingFor {
    pub principal: String,
    pub workspace: String,
    pub session: String,
    pub policy_epoch: u64,
    pub source: DataSource,
    /// The arrangement of the displays in the picture that coordinates were
    /// read from. Without a picture it is the present one.
    pub picture: Option<LayoutEpoch>,
}

/// Judges desktop steps with the application's policy.
///
/// A step the policy denies never reaches the desktop. One that needs approval
/// goes on, because only the panel of the control process can give it.
pub struct ComputerUseDriver {
    control: Arc<dyn ControlPort>,
    policy: Arc<dyn PolicyEngine>,
    kill_switch: Arc<dyn KillSwitch>,
    recorder: Arc<TrajectoryRecorder>,
    autonomy: AutonomyMode,
    acting_for: ActingFor,
}

fn blocked(step: &ComputerStep, started: Instant, app: &str, reason: String) -> ComputerStepReport {
    ComputerStepReport {
        index: step.index,
        executed: false,
        post_satisfied: false,
        blocked: Some(reason),
        app_bundle_id: app.to_string(),
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

impl ComputerUseDriver {
    pub fn new(
        control: Arc<dyn ControlPort>,
        policy: Arc<dyn PolicyEngine>,
        kill_switch: Arc<dyn KillSwitch>,
        recorder: Arc<TrajectoryRecorder>,
        autonomy: AutonomyMode,
        acting_for: ActingFor,
    ) -> Self {
        Self {
            control,
            policy,
            kill_switch,
            recorder,
            autonomy,
            acting_for,
        }
    }

    async fn run_step(
        &self,
        step: &ComputerStep,
        element: Option<String>,
        started: Instant,
    ) -> ComputerStepReport {
        let stopped = |app: &str| blocked(step, started, app, "kill switch engaged".into());
        if self.kill_switch.engaged() {
            return stopped("");
        }
        let query = ObserveQuery {
            event: Some(step.event.clone()),
        };
        let seen = match self.control.observe(query).await {
            Ok(seen) => seen,
            Err(error) => {
                return blocked(step, started, "", format!("inspection failed: {error}"));
            }
        };
        let app = seen.app;
        if !seen.complete {
            let reason = "denied: incomplete AX inspection".into();
            return blocked(step, started, &app, reason);
        }
        let decision = self.policy.evaluate(&ActionRequest {
            actor: ProcessRole::ComputerUseAgent,
            run_id: Some(self.recorder.run_id().clone()),
            autonomy: self.autonomy,
            kind: ActionKind::InputInject {
                app_bundle_id: app.clone(),
                target: seen.sensitive,
                text_len: step.event.text_len(),
            },
            context: Value::Null,
        });
        let rule = match &decision {
            PolicyDecision::Allow => String::new(),
            PolicyDecision::Deny { rule, .. } | PolicyDecision::RequireApproval { rule, .. } => {
                rule.clone()
            }
        };
        self.recorder.emit(TrajectoryEvent::PolicyDecision {
            action: format!("input_inject:{app}"),
            decision: decision.label().to_string(),
            rule,
        });
        if let PolicyDecision::Deny { reason, .. } = decision {
            return blocked(step, started, &app, format!("denied: {reason}"));
        }
        if self.kill_switch.engaged() {
            return stopped(&app);
        }
        let ActingFor {
            principal,
            workspace,
            session,
            policy_epoch,
            source,
            picture,
        } = self.acting_for.clone();
        let judged = ControlStep {
            step: step.clone(),
            expected_app: app.clone(),
            expected_element: element,
            surface_generation: seen.surface_generation,
            layout: picture
                .filter(|_| !layout::points(&step.event).is_empty())
                .unwrap_or(seen.layout),
            source,
            principal,
            workspace,
            session,
            policy_epoch,
            autonomy: self.autonomy,
        };
        match self.control.step(judged).await {
            Ok(outcome) => outcome.report,
            Err(error) => blocked(step, started, &app, format!("control failed: {error}")),
        }
    }

    pub async fn execute_step(&self, step: ComputerStep) -> ComputerStepReport {
        self.execute_on(step, None).await
    }

    /// Runs a step that was meant for one element, given by its digest.
    pub async fn execute_on(
        &self,
        step: ComputerStep,
        element: Option<String>,
    ) -> ComputerStepReport {
        let started = Instant::now();
        let report = self.run_step(&step, element, started).await;
        self.recorder.emit(TrajectoryEvent::ComputerStep {
            report: report.clone(),
        });
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::CancelToken;
    use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
    use lattice_base::runtime::lock;
    use lattice_control_core::protocol::{
        CaptureQuery, CapturedPicture, ControlObservation, StepOutcome,
    };
    use lattice_control_core::sink::HostClass;
    use lattice_harness_api::computer::{InputEvent, PostCondition};
    use lattice_harness_api::ids::RunId;
    use lattice_harness_api::security::SensitiveSurface;
    use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
    use std::sync::Mutex;

    struct Helper {
        app: &'static str,
        secret: bool,
        complete: bool,
        steps: Mutex<Vec<ControlStep>>,
    }

    impl ControlPort for Helper {
        fn observe<'a>(
            &'a self,
            _query: ObserveQuery,
        ) -> BoxFuture<'a, HarnessResult<ControlObservation>> {
            Box::pin(async move {
                Ok(ControlObservation {
                    app: self.app.into(),
                    title: "Untitled".into(),
                    complete: self.complete,
                    sensitive: self.secret.then_some(SensitiveSurface::SecureTextField),
                    host: HostClass::Ordinary,
                    surface_generation: 4,
                    focus: None,
                    layout: LayoutEpoch::default(),
                })
            })
        }

        fn step<'a>(&'a self, step: ControlStep) -> BoxFuture<'a, HarnessResult<StepOutcome>> {
            Box::pin(async move {
                let report = ComputerStepReport {
                    index: step.step.index,
                    executed: true,
                    post_satisfied: true,
                    blocked: None,
                    app_bundle_id: self.app.into(),
                    duration_ms: 1,
                };
                lock(&self.steps).push(step);
                Ok(StepOutcome {
                    report,
                    verdict: None,
                    lease: None,
                })
            })
        }

        fn capture<'a>(
            &'a self,
            _query: CaptureQuery,
        ) -> BoxFuture<'a, HarnessResult<CapturedPicture>> {
            Box::pin(async move { Err(HarnessError::unsupported("capture")) })
        }
    }

    fn helper(app: &'static str) -> Helper {
        Helper {
            app,
            secret: false,
            complete: true,
            steps: Mutex::default(),
        }
    }

    async fn run(
        helper: Helper,
        autonomy: AutonomyMode,
        kill: CancelToken,
    ) -> (ComputerStepReport, Vec<ControlStep>) {
        let policy = DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
            "/Users/me",
            "/Users/me/.ltcai",
            "/Users/me/work",
        ));
        let helper = Arc::new(helper);
        let report = ComputerUseDriver::new(
            helper.clone(),
            Arc::new(policy),
            Arc::new(kill),
            Arc::new(TrajectoryRecorder::new(RunId::new("run"), None)),
            autonomy,
            ActingFor {
                principal: "me".into(),
                workspace: "home".into(),
                session: "run".into(),
                policy_epoch: 9,
                source: DataSource::UserDirect,
                picture: None,
            },
        )
        .execute_step(ComputerStep {
            index: 0,
            intent: "type a query".to_string(),
            event: InputEvent::Type {
                text: "hello".to_string(),
            },
            post: PostCondition::Unchecked,
            timeout_ms: 50,
        })
        .await;
        let steps = lock(&helper.steps).clone();
        (report, steps)
    }

    #[tokio::test]
    async fn what_policy_denies_never_reaches_the_control_process() {
        let secret = Helper {
            secret: true,
            ..helper("com.apple.Safari")
        };
        let hidden = Helper {
            complete: false,
            ..helper("com.apple.Safari")
        };
        for refused in [secret, hidden, helper("com.apple.keychainaccess")] {
            let (report, steps) = run(refused, AutonomyMode::Trusted, CancelToken::new()).await;
            assert!(!report.executed);
            assert!(report.blocked.expect("reason").starts_with("denied"));
            assert!(steps.is_empty());
        }
        let stopped = CancelToken::new();
        stopped.cancel();
        let (report, steps) = run(helper("com.apple.Safari"), AutonomyMode::Trusted, stopped).await;
        assert_eq!(report.blocked.as_deref(), Some("kill switch engaged"));
        assert!(steps.is_empty());
    }

    #[tokio::test]
    async fn an_allowed_step_carries_who_it_is_for_and_what_was_judged() {
        for autonomy in [AutonomyMode::Trusted, AutonomyMode::Strict] {
            let (report, steps) =
                run(helper("com.apple.Safari"), autonomy, CancelToken::new()).await;
            assert!(report.executed && report.post_satisfied);
            assert_eq!(steps.len(), 1);
            assert_eq!(steps[0].expected_app, "com.apple.Safari");
            assert_eq!((steps[0].surface_generation, steps[0].policy_epoch), (4, 9));
            assert_eq!(steps[0].autonomy, autonomy);
        }
    }
}
