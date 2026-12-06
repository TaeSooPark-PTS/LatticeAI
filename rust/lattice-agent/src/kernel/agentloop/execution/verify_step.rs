use super::*;

impl Runtime {
    pub(in crate::kernel::agentloop) async fn enforce_or_repair_grounded_final(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
    ) {
        use crate::kernel::transcript::rag_grounding::{
            abstention_message, build_evidence_card, extract_evidence_passages,
            verify_grounded_answer, GroundingDefect,
        };
        let passages = extract_evidence_passages(&ctx.transcript);
        let report = verify_grounded_answer(&ctx.final_message, &passages);
        if report.is_clean() {
            return;
        }
        if report.has(GroundingDefect::ZeroActiveEvidenceHallucination) {
            ctx.final_message = abstention_message(&req.message);
            ctx.trace.decision(
                "execute",
                "grounded_abstention_enforced",
                &[("report", report.to_detail())],
            );
            return;
        }
        let card = build_evidence_card(&passages, 1600);
        let defects = report
            .defects
            .iter()
            .map(|d| d.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let details = report.details.join("; ");
        let repair_context = format!(
            "{card}\n\n[USER REQUEST]\n{}\n\n[DRAFT ANSWER WITH GROUNDING DEFECTS ({defects}: {details})]\n{}\n\n\
Rewrite the answer so that every number, polarity, and claim strictly matches ONLY the [ACTIVE GROUNDED EVIDENCE] passages above, \
never uses [SUPERSEDED] facts, and cites active sources (e.g. [1], [2]). Reply with the corrected answer text only.",
            req.message.trim(),
            ctx.final_message.trim(),
        );
        let model_id = ctx.executing_model.clone().or(req.executing_model.clone());
        let Ok(raw) = self
            .deps
            .worker
            .llm(Completion {
                model_id: model_id.as_deref(),
                history: &[],
                message:
                    "Rewrite the final answer strictly grounded in [ACTIVE GROUNDED EVIDENCE].",
                context: &repair_context,
                max_tokens: self.deps.phase_budgets.execute_tokens.min(512),
                temperature: 0.0,
                stop: &[],
                prefix: "",
            })
            .await
        else {
            return;
        };
        ctx.trace.llm_call("execute", model_id.as_deref());
        let candidate = if let Ok((parsed, _)) = extract_action_details(&raw) {
            let msg = py_str_or_empty(parsed.get("message"));
            if !msg.trim().is_empty() {
                msg.trim().to_string()
            } else {
                parsed
                    .get("args")
                    .and_then(|a| a.get("message"))
                    .map(py_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            }
        } else {
            let stripped = match lattice_agent_parse::parse::channel::channel_payload(&raw) {
                Some(payload) => crate::kernel::agentloop::guided::strip_control_tokens(&payload),
                None => crate::kernel::agentloop::guided::strip_control_tokens(&raw),
            };
            stripped.trim().to_string()
        };
        if !candidate.is_empty() {
            let draft_before = ctx.final_message.trim().to_string();
            ctx.final_message = candidate;
            let mut after = verify_grounded_answer(&ctx.final_message, &passages);
            if !after.is_clean() && ctx.final_message.trim() != draft_before {
                if let Some(synthesized) =
                    crate::kernel::transcript::synthesize_active_evidence_answer(&passages)
                {
                    ctx.final_message = synthesized;
                    after = verify_grounded_answer(&ctx.final_message, &passages);
                }
            }
            ctx.trace.decision(
                "execute",
                "grounded_answer_repaired",
                &[("before", report.to_detail()), ("after", after.to_detail())],
            );
        }
    }

    pub(in crate::kernel::agentloop) async fn refine_synthesis_coverage(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
        model_id: Option<&str>,
    ) {
        use crate::kernel::agentloop::synthesis::{
            build_evidence_scaffold, build_synthesis_refinement_prompt, check_synthesis_coverage,
            collect_evidence_sources,
        };
        if crate::kernel::transcript::rag_grounding::is_abstention(&ctx.final_message) {
            return;
        }
        let sources = collect_evidence_sources(&ctx.transcript, 8);
        if sources.len() < 2 {
            return;
        }
        let before = check_synthesis_coverage(&ctx.final_message, &sources);
        if before.is_complete() {
            return;
        }
        let scaffold = build_evidence_scaffold(&req.message, &ctx.transcript, 1400);
        if scaffold.is_empty() {
            return;
        }
        let prompt = build_synthesis_refinement_prompt(
            &req.message,
            &ctx.final_message,
            &scaffold,
            &before.missing_sources,
        );
        let Ok(raw) = self
            .deps
            .worker
            .llm(Completion {
                model_id,
                history: &[],
                message: "Revise the answer to cover all listed evidence sources.",
                context: &prompt,
                max_tokens: self.deps.phase_budgets.execute_tokens.min(512),
                temperature: 0.0,
                stop: &[],
                prefix: "",
            })
            .await
        else {
            return;
        };
        ctx.trace.llm_call("execute", model_id);
        let candidate = match lattice_agent_parse::parse::channel::channel_payload(&raw) {
            Some(payload) => crate::kernel::agentloop::guided::strip_control_tokens(&payload),
            None => crate::kernel::agentloop::guided::strip_control_tokens(&raw),
        }
        .trim()
        .to_string();
        if candidate.is_empty() {
            return;
        }
        let after = check_synthesis_coverage(&candidate, &sources);
        if !after.echoed_instruction
            && !after.is_stub
            && (after.covered_sources >= before.covered_sources
                || before.echoed_instruction
                || before.is_stub)
        {
            ctx.final_message = candidate;
            ctx.trace.decision(
                "execute",
                "synthesis_coverage_refined",
                &[("before", before.to_detail()), ("after", after.to_detail())],
            );
        }
    }
}
