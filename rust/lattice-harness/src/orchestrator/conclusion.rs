use super::*;

impl Orchestrator {
    pub(super) async fn conclude(
        &self,
        context: &StepContext<'_>,
        state: &mut RunState,
        answer: String,
    ) -> HarnessResult<StepResult> {
        let (answer, _) = lattice_text::units::check_answer(&answer);
        state
            .transcript
            .push(ChatMessage::text(Role::Assistant, answer.clone()));
        let verifier = match &self.deps.verifier {
            Some(verifier) if self.config.verify => verifier,
            _ => {
                return Ok(StepResult::Finished(Finish {
                    status: RunStatus::Succeeded,
                    answer,
                    verification: None,
                    reason: None,
                }));
            }
        };
        let evidence: Vec<String> = state
            .tool_reports
            .iter()
            .rev()
            .take(EVIDENCE_REPORTS)
            .map(|report| format!("{}: {}", report.invocation.tool, report.observation()))
            .collect();
        let verified = verifier
            .verify(VerificationRequest {
                run_id: context.request.run_id.clone(),
                goal: context.request.task.clone(),
                claim: answer.clone(),
                evidence,
                artifacts: Vec::new(),
            })
            .await;
        let report = match verified {
            Ok(report) => report,
            Err(error) => {
                return Ok(StepResult::Finished(Finish {
                    status: RunStatus::NeedsReview,
                    answer,
                    verification: None,
                    reason: Some(format!("verifier unavailable: {error}")),
                }));
            }
        };
        context.recorder.emit(TrajectoryEvent::Verification {
            verdict: report.verdict,
            reasons: report.reasons.clone(),
        });
        match report.verdict {
            Verdict::Pass => Ok(StepResult::Finished(Finish {
                status: RunStatus::Succeeded,
                answer,
                verification: Some(report),
                reason: None,
            })),
            Verdict::NeedsReview => Ok(StepResult::Finished(Finish {
                status: RunStatus::NeedsReview,
                answer,
                verification: Some(report),
                reason: Some("verifier could not confirm the result".to_string()),
            })),
            Verdict::Fail => {
                let reasons = report.reasons.join("; ");
                let action = self.trip(
                    state,
                    context.recorder,
                    "verify",
                    &context.request.task,
                    &reasons,
                );
                if action == BreakerAction::Abort {
                    return Ok(StepResult::Finished(Finish {
                        status: RunStatus::Failed,
                        answer,
                        verification: Some(report),
                        reason: Some("verification failed repeatedly".to_string()),
                    }));
                }
                state.transcript.push(ChatMessage::text(
                    Role::User,
                    format!("Verification failed: {reasons}. Fix the problems and answer again."),
                ));
                Ok(StepResult::Breaker(
                    action,
                    format!("verification failed: {reasons}"),
                ))
            }
        }
    }
}
