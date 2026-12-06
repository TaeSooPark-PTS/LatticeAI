use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
use lattice_harness_api::model::{ChatMessage, Role};
use serde_json::Value;

use super::layout::{turns_with_recordings, ExecutorLayout, ExecutorTurns, NEXT_STEP};
use crate::kernel::agentloop::{RunRequest, Runtime};
use crate::kernel::state::AgentRunContext;
use crate::kernel::transcript::{compact_transcript, files_written};
use lattice_agent_parse::parse::pystr::py_str;
use lattice_agent_parse::profile::AgentProfile;

pub struct ExecutorFrame {
    pub policy: String,
    pub session: String,
    pub request: String,
    pub corrections: String,
    pub written: String,
    pub history: Vec<Value>,
}

impl ExecutorFrame {
    pub fn legacy(&self) -> String {
        format!(
            "{}{}{}{}{}\n\nExecution transcript:\n{}",
            self.policy,
            self.session,
            self.written,
            self.request,
            self.corrections,
            serde_json::to_string_pretty(&self.history).unwrap_or_default()
        )
    }

    pub fn to_segments(&self, next_step_prompt: &str) -> Vec<PromptSegment> {
        let mut segments = Vec::with_capacity(self.history.len() + 4);
        segments.push(PromptSegment {
            category: ContextCategory::SystemPolicy,
            stability: Stability::Static,
            message: ChatMessage::text(Role::System, self.policy.clone()),
        });
        let session_text = format!("{}{}", self.session, self.request);
        if !session_text.trim().is_empty() {
            segments.push(PromptSegment {
                category: ContextCategory::ProceduralMemory,
                stability: Stability::SessionStable,
                message: ChatMessage::text(Role::System, session_text),
            });
        }
        for step in &self.history {
            let compact = serde_json::to_string(step).unwrap_or_default();
            segments.push(PromptSegment {
                category: ContextCategory::History,
                stability: Stability::History,
                message: ChatMessage::text(Role::Assistant, compact),
            });
        }
        let tail = format!("{}{}{}", next_step_prompt, self.written, self.corrections);
        segments.push(PromptSegment {
            category: ContextCategory::UserTurn,
            stability: Stability::TurnVolatile,
            message: ChatMessage::text(Role::User, tail),
        });
        segments
    }
}

impl Runtime {
    pub fn executor_turns(
        &self,
        ctx: &AgentRunContext,
        req: &RunRequest,
        profile: AgentProfile,
    ) -> ExecutorTurns {
        if self.deps.executor_layout == ExecutorLayout::Legacy {
            return ExecutorTurns {
                system: self.executor_context(ctx, req, profile),
                history: Vec::new(),
                message: NEXT_STEP.to_string(),
                tail: NEXT_STEP.to_string(),
                folded: 0,
                units: 0,
            };
        }
        let budget = self.deps.transcript_budget;
        let context_chars = if profile.lean_context {
            budget.context_chars / 3
        } else {
            budget.context_chars
        };
        turns_with_recordings(
            &self.executor_frame(ctx, req, profile),
            &ctx.transcript,
            &ctx.executor_sent,
            budget.result_chars.min(profile.result_chars),
            context_chars,
        )
    }

    pub fn executor_frame(
        &self,
        ctx: &AgentRunContext,
        req: &RunRequest,
        profile: AgentProfile,
    ) -> ExecutorFrame {
        let active: Vec<String> = ctx
            .corrections
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(py_str)
            .collect();
        let corrections_hint = if active.is_empty() {
            String::new()
        } else {
            format!(
                "\n\nCritic corrections from previous attempt:\n{}",
                active
                    .iter()
                    .map(|hint| format!("- {hint}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        let budget = self.deps.transcript_budget;
        let window = budget.window.min(profile.transcript_window);
        let bounded = compact_transcript(
            &ctx.transcript,
            window,
            budget.result_chars.min(profile.result_chars),
        );
        let conversation_block = if profile.lean_context {
            String::new()
        } else {
            let recent = req
                .recent_conversation
                .as_deref()
                .filter(|text| !text.is_empty())
                .unwrap_or("(none)");
            format!("\n\nRecent conversation:\n{recent}")
        };
        let written = files_written(&ctx.transcript, &self.deps.file_create_actions);
        let written_hint = if written.is_empty() || profile.lean_context {
            String::new()
        } else {
            format!(
                "\n\nFiles written by this run so far (they exist in the workspace now):\n{}",
                written
                    .iter()
                    .map(|path| format!("- {path}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        ExecutorFrame {
            policy: self.deps.prompts.executor_prompt(
                profile,
                &self.prompt_action_names_with_ctx(ctx, &req.message, profile),
                &req.skills,
            ),
            session: format!(
                "\n\n[LANGUAGE HINT: {}]\nWorkspace root: {}{}\n\nPLAN:\n{}",
                req.language_hint,
                self.deps.workspace.root().display(),
                self.project_block(ctx),
                serde_json::to_string(&ctx.plan).unwrap_or_default()
            ),
            request: format!("{conversation_block}\n\nUser request: {}", req.message),
            corrections: corrections_hint,
            written: written_hint,
            history: bounded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn executor_frame_segments_keep_non_volatile_prefix_identical_across_steps() {
        let step1 = ExecutorFrame {
            policy: "Rules and tools".into(),
            session: "\n\n[LANGUAGE HINT: en]\nWorkspace root: /ws\n\nPLAN:\n[]".into(),
            request: "\n\nUser request: check files".into(),
            corrections: String::new(),
            written: String::new(),
            history: vec![json!({"action": "list_dir", "result": "a.txt"})],
        };
        let step2 = ExecutorFrame {
            policy: step1.policy.clone(),
            session: step1.session.clone(),
            request: step1.request.clone(),
            corrections: "\n\nCritic corrections:\n- verify content".into(),
            written: "\n\nFiles written:\n- out.txt".into(),
            history: vec![
                json!({"action": "list_dir", "result": "a.txt"}),
                json!({"action": "write_file", "result": "ok"}),
            ],
        };
        let segs1 = step1.to_segments("Execute the next step.");
        let segs2 = step2.to_segments("Execute the next step.");
        assert!(segs1.is_sorted_by_key(|s| s.stability));
        assert!(segs2.is_sorted_by_key(|s| s.stability));
        let stable1: Vec<_> = segs1
            .iter()
            .take_while(|s| s.stability < Stability::TurnVolatile)
            .collect();
        assert_eq!(stable1.len(), 3);
        for (idx, seg) in stable1.iter().enumerate() {
            assert_eq!(segs2[idx], **seg);
        }
    }
}
