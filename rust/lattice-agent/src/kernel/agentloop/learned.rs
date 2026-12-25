//! Running what earlier runs taught.
//!
//! An approved procedure takes the place of the planner, of the calls the model would choose and
//! of the critic. Every call still goes through the same gates as a call chosen by a model, and
//! the model takes over as soon as a step does not go as it did before.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use super::execution::{Chosen, StepFlow};
use super::{RunRequest, Runtime};
use crate::kernel::procedure::{
    last_result, observe, result_texts, successful_steps, LearnedProcedure,
};
use crate::kernel::state::{AgentRunContext, AgentState};
use crate::tools::CallScope;

pub(super) const PLAN_KEY: &str = "procedure";
const STARTED: &str = "procedure_started";
const FINISHED: &str = "procedure_finished";

fn scope_of(req: &RunRequest) -> CallScope {
    CallScope {
        user_email: req.user_email.clone(),
        workspace_id: req.workspace_id.clone(),
    }
}

fn plan_steps(learned: &LearnedProcedure) -> Value {
    let none = Vec::new();
    let steps = learned.procedure.describe_steps();
    let filled = steps.into_iter().enumerate().map(|(index, mut step)| {
        if let Some(args) = learned.procedure.args(index, &learned.parameters, &none) {
            step["args"] = Value::Object(args);
        }
        let target = step["args"]["path"].as_str().unwrap_or_default();
        let action = step["action"].as_str().unwrap_or_default();
        step["description"] = json!(format!("{action} {target}").trim());
        step
    });
    Value::Array(filled.collect())
}

fn decided(ctx: &AgentRunContext, decision: &str) -> bool {
    ctx.trace
        .events
        .iter()
        .any(|event| event["kind"] == json!("decision") && event["decision"] == json!(decision))
}

impl Runtime {
    async fn learned_for(&self, req: &RunRequest) -> Option<LearnedProcedure> {
        let book = Arc::clone(self.deps.procedures.as_ref()?);
        let (scope, request) = (scope_of(req), req.message.clone());
        tokio::task::spawn_blocking(move || book.find(&scope, &request))
            .await
            .ok()
            .flatten()
            .filter(|learned| learned.procedure.steps.len() <= req.max_steps as usize)
    }

    pub(super) async fn plan_from_procedure(&self, req: &RunRequest) -> Option<Map<String, Value>> {
        let learned = self.learned_for(req).await?;
        let plan = json!({
            "action": "plan", "state": "PLAN",
            "goal": learned.title,
            "steps": plan_steps(&learned),
            "requires_approval": false,
            "rollback_strategy": "none",
            "estimated_steps": learned.procedure.steps.len(),
            PLAN_KEY: learned.id,
        });
        plan.as_object().cloned()
    }

    /// The procedure this plan was made from, if it is still approved and nobody edited the plan.
    async fn planned_procedure(
        &self,
        ctx: &AgentRunContext,
        req: &RunRequest,
    ) -> Option<LearnedProcedure> {
        let id = ctx.plan.get(PLAN_KEY)?.as_str()?.to_string();
        let learned = self.learned_for(req).await?;
        (learned.id == id && ctx.plan.get("steps") == Some(&plan_steps(&learned)))
            .then_some(learned)
    }

    /// Runs the planned procedure. Returns whether nothing is left for the model to do.
    pub(super) async fn follow_procedure(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
    ) -> bool {
        let untouched = !ctx
            .transcript
            .iter()
            .any(|step| step["state"] == json!(AgentState::Executing.as_str()));
        let learned = match untouched {
            true => self.planned_procedure(ctx, req).await,
            false => None,
        };
        let Some(learned) = learned else {
            return false;
        };
        let id = [(PLAN_KEY, json!(learned.id))];
        ctx.trace.decision("execute", STARTED, &id);
        let mut results = Vec::new();
        for (index, step) in learned.procedure.steps.iter().enumerate() {
            let from = ctx.transcript.len();
            let args = learned.procedure.args(index, &learned.parameters, &results);
            let flow = match args {
                Some(args) => {
                    let call = Chosen {
                        name: &step.action,
                        thoughts: "",
                        args,
                        final_message: None,
                    };
                    self.perform_action(ctx, req, call).await
                }
                None => StepFlow::Break,
            };
            match (flow, last_result(ctx, from)) {
                (StepFlow::Continue, Some(result)) => results.push(result_texts(result)),
                _ => {
                    ctx.trace.decision("execute", "procedure_stopped", &id);
                    return false;
                }
            }
        }
        ctx.trace.decision("execute", FINISHED, &id);
        let Some(answer) = learned.procedure.answer(&learned.parameters, &results) else {
            return false;
        };
        let end = Chosen {
            name: "final",
            thoughts: "",
            args: Map::new(),
            final_message: Some(json!(answer)),
        };
        matches!(self.perform_action(ctx, req, end).await, StepFlow::Finished)
    }

    /// Passes a run that did exactly what its approved procedure says. Anything else is left to
    /// the critic.
    pub(super) async fn procedure_verdict(
        &self,
        ctx: &AgentRunContext,
        req: &RunRequest,
    ) -> Option<Map<String, Value>> {
        if ctx.retry_count > 0 || !decided(ctx, FINISHED) {
            return None;
        }
        let learned = self.planned_procedure(ctx, req).await?;
        learned.procedure.answer.as_ref()?;
        let steps = successful_steps(ctx)?;
        let written = steps
            .iter()
            .filter(|step| self.deps.file_create_actions.contains(&step.action))
            .all(|step| {
                let path = step.args.get("path").and_then(Value::as_str);
                path.is_none_or(|path| self.governed_path_exists(&step.action, path))
            });
        if !written || !learned.procedure.leads_to(&req.message, &steps) {
            return None;
        }
        let verdict = json!({
            "verdict": "PASS",
            "next_state": "DONE",
            "reason": "every step of the approved procedure ran as it was approved",
            "corrections": [],
            "confidence": 1.0,
            "verdict_source": PLAN_KEY,
        });
        verdict.as_object().cloned()
    }

    /// Keeps a finished run for learning, or counts the use of the procedure it followed.
    pub async fn remember_run(&self, ctx: &AgentRunContext, req: &RunRequest) {
        let Some(book) = self.deps.procedures.as_ref().map(Arc::clone) else {
            return;
        };
        let scope = scope_of(req);
        let id = ctx.plan.get(PLAN_KEY).and_then(Value::as_str);
        let used = id.filter(|_| decided(ctx, STARTED)).map(str::to_string);
        let calls = ctx.trace.summary()["llm_calls"].as_u64().unwrap_or(0);
        let finished = decided(ctx, FINISHED) && ctx.state == AgentState::Done;
        let run = observe(&req.message, ctx);
        let kept = tokio::task::spawn_blocking(move || match (used, run) {
            (Some(id), _) => book.used(&scope, &id, calls, finished),
            (None, Some(run)) => book.learn(&scope, &run),
            (None, None) => {}
        });
        if let Err(error) = kept.await {
            tracing::warn!("a finished run was not kept for learning: {error}");
        }
    }
}
