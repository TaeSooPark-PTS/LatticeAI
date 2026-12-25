use super::*;
use crate::kernel::agentloop::test_gate::Checked;

impl Runtime {
    pub(in crate::kernel::agentloop) async fn perform_action(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
        chosen: Chosen<'_>,
    ) -> StepFlow {
        if self.disconnected() {
            return StepFlow::Break;
        }
        let Chosen {
            name,
            thoughts,
            mut args,
            final_message,
        } = chosen;
        let original = name.to_string();

        let catalog = if original == "final" {
            Vec::new()
        } else {
            self.run_catalog(&req.message)
        };
        if original != "final" {
            if let Some(entry) = crate::tools::catalog::entry_for(&catalog, &original) {
                let mut coerced = crate::tools::catalog::coerce_and_unwrap_args(entry, &mut args);
                let snapshot = args.clone();
                let adopted = crate::tools::catalog::adopt_named_args(entry, &snapshot, &mut args);
                if !adopted.is_empty() {
                    coerced.extend(crate::tools::catalog::coerce_and_unwrap_args(
                        entry, &mut args,
                    ));
                    ctx.trace.decision(
                        "execute",
                        "synonym_arg_adopted",
                        &[("action", json!(original)), ("args", json!(adopted))],
                    );
                }
                if !coerced.is_empty() {
                    ctx.trace.decision(
                        "execute",
                        "arg_coerced",
                        &[("action", json!(original)), ("args", json!(coerced))],
                    );
                }
                let filled = crate::tools::catalog::fill_documented_defaults(entry, &mut args);
                if !filled.is_empty() {
                    ctx.trace.decision(
                        "execute",
                        "documented_default_filled",
                        &[("action", json!(original)), ("args", json!(filled))],
                    );
                }
                let stated = self.fill_stated_request_args(ctx, entry, &mut args, req, &catalog);
                if !stated.is_empty() {
                    ctx.trace.decision(
                        "execute",
                        "request_arg_filled",
                        &[("action", json!(original)), ("args", json!(stated))],
                    );
                }
                let picked = self.pick_on_screen(ctx, req, &original, &mut args).await;
                if let screen_pick::Pick::Undecided(message) = picked {
                    return self.refuse_ambiguous_element(ctx, &original, message);
                }
                let resolved = (picked == screen_pick::Pick::Unread)
                    .then(|| self.resolve_ui_element_coords(ctx, req, &original, &mut args))
                    .flatten();
                if let Some((element, cx, cy)) = resolved {
                    ctx.trace.decision(
                        "execute",
                        "ui_element_resolved",
                        &[
                            ("action", json!(original)),
                            ("element", json!(element)),
                            ("x", json!(cx)),
                            ("y", json!(cy)),
                        ],
                    );
                }
                if let Some(missing) = crate::tools::catalog::missing_required(entry, &args) {
                    return self.refuse_incomplete_call(ctx, entry, &original, &args, &missing);
                }
            }
        }

        let name = match crate::tools::catalog::resolve(&original, |bare| {
            self.deps.policies.tools.contains_key(bare)
                || self.deps.tool_names.iter().any(|known| known == bare)
        }) {
            crate::tools::catalog::Resolved::Native(bare) => bare.to_string(),
            crate::tools::catalog::Resolved::External(_) => {
                let flow = self
                    .dispatch_external(ctx, req, &original, thoughts, &args)
                    .await;
                self.steer_to_write_target(ctx, req, &original);
                return flow;
            }
        };

        if self.deps.scoped_knowledge_tools.contains(&name) {
            args.insert(
                "workspace_id".into(),
                json!(req
                    .workspace_id
                    .clone()
                    .unwrap_or_else(|| "personal".into())),
            );
            args.insert(
                "user_email".into(),
                json!(req.user_email.clone().unwrap_or_else(|| "local".into())),
            );
        }

        if name == "final" {
            let said = match final_message {
                None => crate::kernel::agentloop::localized_run_message(
                    "agent.completed_fallback",
                    &req.language_hint,
                ),
                Some(message) => py_str_or_empty(Some(&message)),
            };
            let settled =
                complete_created_files(&said, &ctx.transcript, &self.deps.file_create_actions);
            ctx.final_message =
                complete_counted_and_summarized(&settled, &req.message, &ctx.transcript);
            if crate::kernel::transcript::rag_grounding::transcript_has_evidence(&ctx.transcript) {
                self.enforce_or_repair_grounded_final(ctx, req).await;
            }
            let exec_model = ctx.executing_model.clone().or(req.executing_model.clone());
            if self.profile(exec_model.as_deref()).decomposed {
                self.refine_synthesis_coverage(ctx, req, exec_model.as_deref())
                    .await;
            }
            ctx.transcript.push(json!({
                "state": AgentState::Executing.as_str(),
                "action": "final", "thoughts": thoughts,
            }));
            ctx.trace.decision("execute", "final", &[]);
            self.emit_step("execute", "final", &[]);
            ctx.state = AgentState::Verifying;
            return StepFlow::Finished;
        }

        if self.is_repeated_create(ctx, &name, &args) {
            ctx.transcript.push(json!({
                "state": AgentState::Executing.as_str(),
                "action": name,
                "error": "LOOP_DETECTED: identical action+args repeated — halted.",
            }));
            ctx.trace
                .decision("execute", "loop_detected", &[("tool", json!(name))]);
            self.emit_step(
                "execute",
                "blocked",
                &[("action", json!(name)), ("reason", json!("loop_detected"))],
            );
            return StepFlow::Break;
        }

        if self.deps.file_create_actions.contains(&name) && copies_the_example(&args) {
            ctx.transcript.push(json!({
                "state": AgentState::Executing.as_str(),
                "action": name,
                "args": Value::Object(args.clone()),
                "error": "COPIED_EXAMPLE: the reply repeated the prompt's worked example \
            instead of doing the task. Nothing was written.",
            }));
            let hint = "Your last reply copied the example from the instructions. \
The example only shows the JSON shape — write the file this request actually asks for, \
with its own path and its own content.";
            if !ctx.corrections.iter().any(|known| py_str(known) == hint) {
                ctx.corrections.push(json!(hint));
                ctx.trace.correction("execute", hint);
            }
            ctx.trace
                .decision("execute", "copied_example", &[("tool", json!(name))]);
            self.emit_step(
                "execute",
                "blocked",
                &[("action", json!(name)), ("reason", json!("copied_example"))],
            );
            return StepFlow::Continue;
        }

        if name == "clear_history" {
            let keep_last = args.get("keep_last").cloned().unwrap_or(json!(0));
            let mut call = Map::new();
            call.insert("keep_last".into(), keep_last);
            let origin =
                crate::kernel::trust::context_label(req, &ctx.project_context, &ctx.transcript);
            self.note_grounds(ctx, req);
            let outcome = self.run_tool("clear_history", &call, req, origin).await;
            let mut step = json!({
                "state": AgentState::Executing.as_str(),
                "action": name, "thoughts": thoughts,
                "args": Value::Object(args.clone()),
            });
            let ok = match outcome {
                ToolOutcome::Result(result) => {
                    step["result"] = result;
                    true
                }
                ToolOutcome::Error(error) => {
                    step["error"] = json!(error);
                    false
                }
            };
            ctx.transcript.push(step);
            self.emit_step(
                "execute",
                "tool",
                &[("action", json!(name)), ("ok", json!(ok))],
            );
            return StepFlow::Continue;
        }

        let dispatched = Dispatched {
            original: &original,
            name: &name,
            thoughts,
        };
        if self.govern_and_dispatch(ctx, req, dispatched, &args).await {
            self.steer_to_write_target(ctx, req, &original);
            self.repair_with_documented_default(ctx, req, &catalog, dispatched, args)
                .await;
        }
        StepFlow::Continue
    }

    pub(in crate::kernel::agentloop) async fn govern_and_dispatch(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
        dispatched: Dispatched<'_>,
        args: &Map<String, Value>,
    ) -> bool {
        if self.disconnected() {
            return false;
        }
        let Dispatched {
            original,
            name,
            thoughts,
        } = dispatched;
        let policy = self.deps.policies.policy_for(name, args);
        let call = Call {
            name,
            thoughts,
            args,
            policy: &policy,
        };
        let checked = self.check_test(ctx, req, call).await;
        if matches!(checked, Checked::Refused) {
            remember_catalog_name(ctx, name, original);
            return false;
        }
        let (proposed, allows_additive) = self.governor_review(ctx, req, call).await;
        if proposed {
            if let Checked::Test(test) = checked {
                Self::note_test(ctx, test);
            }
            remember_catalog_name(ctx, name, original);
            return false;
        }
        if self.disconnected() || self.blocked_by_gates(ctx, req, call, allows_additive) {
            remember_catalog_name(ctx, name, original);
            return false;
        }
        self.dispatch_step(ctx, req, call).await;
        if let Checked::Test(test) = checked {
            Self::note_test(ctx, test);
        }
        remember_catalog_name(ctx, name, original);
        true
    }
}
