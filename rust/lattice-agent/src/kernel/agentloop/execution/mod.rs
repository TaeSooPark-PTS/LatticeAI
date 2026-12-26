use std::collections::BTreeSet;

use serde_json::{json, Map, Value};

use super::gates::Call;
use super::{RunRequest, Runtime};
use crate::kernel::state::{AgentRunContext, AgentState, SentTurn};
use crate::kernel::transcript::{complete_counted_and_summarized, complete_created_files};
use crate::seam::worker::{Completion, ToolOutcome, WorkerError};
use lattice_base::pystr::{char_slice, is_truthy, py_str, py_str_or_empty};
use lattice_text::parse::action::extract_action_details;
use lattice_text::profile::AgentProfile;

pub mod layout;
pub mod prompt;
mod repair;
use repair::*;

pub fn request_wants_web(request: &str) -> bool {
    crate::kernel::agentloop::guided::request_wants_web(request)
}

pub fn request_wants_computer_use(request: &str) -> bool {
    crate::kernel::agentloop::guided::request_wants_computer_use(request)
}

pub fn request_wants_knowledge(request: &str) -> bool {
    crate::kernel::agentloop::guided::request_wants_knowledge(request)
}

pub fn url_named_in_request(request: &str) -> Option<String> {
    crate::kernel::agentloop::guided::url_named_in_request(request)
}

pub(in crate::kernel::agentloop) use repair::{
    find_request_ui_element_center, url_from_transcript,
};

pub(in crate::kernel::agentloop) struct Chosen<'a> {
    pub name: &'a str,
    pub thoughts: &'a str,
    pub args: Map<String, Value>,
    pub final_message: Option<Value>,
}

#[derive(Clone, Copy)]
pub(super) struct Dispatched<'a> {
    pub original: &'a str,
    pub name: &'a str,
    pub thoughts: &'a str,
}

pub(in crate::kernel::agentloop) enum StepFlow {
    Continue,
    Break,
    Finished,
}

pub(super) fn remember_catalog_name(ctx: &mut AgentRunContext, dispatched: &str, chosen: &str) {
    if dispatched == chosen {
        return;
    }
    if let Some(step) = ctx.transcript.last_mut() {
        if step.get("action").and_then(Value::as_str) == Some(dispatched) {
            step["action"] = json!(chosen);
        }
    }
}

impl Runtime {
    pub async fn execute(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
    ) -> Result<(), WorkerError> {
        if self.follow_procedure(ctx, req).await {
            return Ok(());
        }
        let model_id = ctx.executing_model.clone().or(req.executing_model.clone());
        let profile = self.resolve_profile(ctx, model_id.as_deref()).await;
        self.consult_named_skill(ctx, req).await;
        if profile.decomposed {
            return self.execute_guided(ctx, req, profile).await;
        }
        let executed = ctx
            .transcript
            .iter()
            .filter(|step| {
                step.get("state").and_then(Value::as_str) == Some(AgentState::Executing.as_str())
            })
            .count() as u32;
        let budget = req.max_steps.saturating_sub(executed).max(1);
        let mut parse_failures = 0u32;
        let mut parse_budget = profile.parse_failure_budget;
        let mut repeat_escalations = 1u32;
        let mut seen_replies: BTreeSet<String> = BTreeSet::new();
        let mut last_failure: Option<String> = None;
        let mut repeated_failures = 0u32;
        let measured_run = self.deps.probe.is_some() && self.deps.agent_profile.is_none();
        let mut adaptive_prefix = false;

        let mut checkpoint: Option<usize> = None;
        for _ in 0..budget {
            let turns = self.executor_turns(ctx, req, profile);
            if checkpoint.map_or(turns.folded > 0, |seen| turns.folded > seen) {
                ctx.trace.decision(
                    "execute",
                    "history_checkpoint",
                    &[
                        ("folded_steps", json!(turns.folded)),
                        ("steps", json!(turns.units)),
                    ],
                );
            }
            checkpoint = Some(turns.folded);
            let raw = self
                .deps
                .worker
                .llm(Completion {
                    model_id: model_id.as_deref(),
                    message: &turns.message,
                    context: &turns.system,
                    history: &turns.history,
                    max_tokens: self.deps.phase_budgets.execute_tokens,
                    temperature: crate::kernel::profile::execute_temperature(profile),
                    stop: &[],
                    prefix: if profile.forced_json_prefix || adaptive_prefix {
                        crate::kernel::profile::EXECUTE_JSON_PREFIX
                    } else {
                        ""
                    },
                })
                .await?;
            ctx.trace.llm_call("execute", model_id.as_deref());

            let mut clean_reply = false;
            let parsed = match extract_action_details(&raw) {
                Ok((action, repairs)) => {
                    ctx.trace.repair("execute", &repairs);
                    clean_reply = repairs.is_empty()
                        && raw.len()
                            <= self
                                .deps
                                .transcript_budget
                                .result_chars
                                .min(profile.result_chars);
                    Some(action)
                }
                Err(error) => match self.fence_rescue(ctx, &raw) {
                    Some(rescued) => {
                        ctx.trace.repair("execute", &["fence_rescue".to_string()]);
                        Some(rescued)
                    }
                    None => {
                        parse_failures += 1;
                        if measured_run
                            && !profile.forced_json_prefix
                            && !adaptive_prefix
                            && parse_failures >= 2
                        {
                            adaptive_prefix = true;
                            ctx.trace.decision(
                                "execute",
                                "adaptive_prefix_enabled",
                                &[
                                    ("profile", json!(profile.name)),
                                    ("parse_failures", json!(parse_failures)),
                                ],
                            );
                        }
                        let fingerprint = raw.trim().to_string();
                        let repeated = !fingerprint.is_empty() && !seen_replies.insert(fingerprint);
                        if repeated && repeat_escalations > 0 && parse_failures >= parse_budget {
                            repeat_escalations -= 1;
                            parse_budget += 1;
                        }
                        let slip = super::fallback::ParseSlip {
                            failures: parse_failures,
                            budget: parse_budget,
                            repeated,
                        };
                        if self.note_parse_failure(ctx, &raw, &error.0, slip, profile) {
                            if self.demote_to_guided(ctx, req, profile) {
                                return self
                                    .execute_guided(ctx, req, lattice_text::profile::GUIDED)
                                    .await;
                            }
                            if self
                                .direct_fallback(ctx, req, model_id.as_deref(), profile)
                                .await?
                            {
                                ctx.state = AgentState::Verifying;
                                return Ok(());
                            }
                            break;
                        }
                        None
                    }
                },
            };
            let Some(action) = parsed else {
                continue;
            };

            let name = py_str_or_empty(action.get("action"));
            let thoughts = char_slice(&py_str_or_empty(action.get("thoughts")), 600).to_string();
            let args: Map<String, Value> = action
                .get("args")
                .filter(|value| is_truthy(value))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let final_message = action.get("message").cloned();

            if name == "final"
                && profile.name != lattice_text::profile::STANDARD.name
                && !Self::has_execution_evidence(ctx)
                && !ctx.steps().is_empty()
            {
                ctx.transcript.push(json!({
                    "state": AgentState::Executing.as_str(),
                    "action": "final",
                    "error": "PREMATURE_FINAL: the run has a plan and no tool has run yet. \
                Nothing was finished.",
                }));
                let hint = "You answered `final` before running anything. The plan's first \
step has not been carried out — send that tool call instead of finishing.";
                if !ctx.corrections.iter().any(|known| py_str(known) == hint) {
                    ctx.corrections.push(json!(hint));
                    ctx.trace.correction("execute", hint);
                }
                ctx.trace.decision("execute", "premature_final", &[]);
                self.emit_step(
                    "execute",
                    "blocked",
                    &[("action", json!("final")), ("reason", json!("premature"))],
                );
                parse_failures += 1;
                if parse_failures >= parse_budget {
                    if self.demote_to_guided(ctx, req, profile) {
                        return self
                            .execute_guided(ctx, req, lattice_text::profile::GUIDED)
                            .await;
                    }
                    if self
                        .direct_fallback(ctx, req, model_id.as_deref(), profile)
                        .await?
                    {
                        ctx.state = AgentState::Verifying;
                        return Ok(());
                    }
                    break;
                }
                continue;
            }

            let recorded_from = ctx.transcript.len();
            let flow = self
                .perform_action(
                    ctx,
                    req,
                    Chosen {
                        name: &name,
                        thoughts: &thoughts,
                        args,
                        final_message,
                    },
                )
                .await;
            if let Some(index) = (recorded_from..ctx.transcript.len()).find(|&index| {
                self.deps.executor_layout == layout::ExecutorLayout::Replay
                    && layout::is_action_step(&ctx.transcript[index])
            }) {
                ctx.executor_sent.insert(
                    index,
                    SentTurn {
                        tail: turns.tail,
                        reply: clean_reply.then_some(raw),
                    },
                );
            }
            if last_step_unknown_action(ctx) {
                let known = self.prompt_action_names(&req.message).join(", ");
                let hint = format!(
                    "Your last reply named an action this run does not have. \
Choose one of these exact names: {known}."
                );
                if !ctx.corrections.iter().any(|known| py_str(known) == hint) {
                    ctx.corrections.push(json!(hint));
                    ctx.trace.correction("execute", &hint);
                }
            }
            if last_step_copied_the_example(ctx) || last_step_unknown_action(ctx) {
                parse_failures += 1;
                if measured_run
                    && !profile.forced_json_prefix
                    && !adaptive_prefix
                    && parse_failures >= 2
                {
                    adaptive_prefix = true;
                    ctx.trace.decision(
                        "execute",
                        "adaptive_prefix_enabled",
                        &[
                            ("profile", json!(profile.name)),
                            ("parse_failures", json!(parse_failures)),
                        ],
                    );
                }
                if parse_failures >= parse_budget {
                    if self.demote_to_guided(ctx, req, profile) {
                        return self
                            .execute_guided(ctx, req, lattice_text::profile::GUIDED)
                            .await;
                    }
                    if self
                        .direct_fallback(ctx, req, model_id.as_deref(), profile)
                        .await?
                    {
                        ctx.state = AgentState::Verifying;
                        return Ok(());
                    }
                    break;
                }
            }
            match failing_dispatch_signature(ctx) {
                Some(signature) => {
                    if last_failure.as_deref() == Some(signature.as_str()) {
                        repeated_failures += 1;
                    } else {
                        repeated_failures = 1;
                    }
                    last_failure = Some(signature);
                }
                None => {
                    last_failure = None;
                    repeated_failures = 0;
                }
            }
            if repeated_failures >= crate::kernel::agentloop::guided::REPEAT_FAILURE_LIMIT {
                ctx.transcript.push(json!({
                    "state": AgentState::Executing.as_str(),
                    "action": name,
                    "error": "LOOP_DETECTED: identical action+args failed repeatedly — halted.",
                }));
                ctx.trace
                    .decision("execute", "loop_detected", &[("tool", json!(name))]);
                self.emit_step(
                    "execute",
                    "blocked",
                    &[("action", json!(name)), ("reason", json!("loop_detected"))],
                );
                if self
                    .direct_fallback(ctx, req, model_id.as_deref(), profile)
                    .await?
                {
                    ctx.state = AgentState::Verifying;
                    return Ok(());
                }
                break;
            }
            match flow {
                StepFlow::Continue => continue,
                StepFlow::Break => break,
                StepFlow::Finished => return Ok(()),
            }
        }

        ctx.state = AgentState::Verifying;
        Ok(())
    }

    fn demote_to_guided(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
        profile: AgentProfile,
    ) -> bool {
        if profile.decomposed || self.deps.probe.is_none() || self.deps.agent_profile.is_some() {
            return false;
        }
        let decision = if Self::has_execution_evidence(ctx) {
            "profile_demoted_mid_run"
        } else {
            "profile_demoted"
        };
        ctx.trace.decision(
            "execute",
            decision,
            &[("from", json!(profile.name)), ("to", json!("guided"))],
        );
        self.emit_step(
            "execute",
            "profile",
            &[("profile", json!({"profile": "guided", "source": decision}))],
        );
        self.set_resolved_profile(lattice_text::profile::GUIDED);
        if let Some(config) = &self.deps.probe {
            if let Some(model_id) = ctx
                .executing_model
                .as_deref()
                .or(req.executing_model.as_deref())
            {
                let verdict = lattice_text::probe::verdict_for(
                    lattice_text::probe::ActionScore::Failed,
                    true,
                );
                crate::kernel::probe::store(config, model_id, crate::VERSION, &verdict);
            }
        }
        true
    }
}

mod dispatch;
mod screen_pick;
mod verify_step;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_dispatch;
#[cfg(test)]
mod tests_governance;
#[cfg(test)]
mod tests_layout;
