use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability, TokenCounter};
use lattice_harness_api::model::{ChatMessage, Role, ToolSpec};
use lattice_harness_api::{HarnessError, HarnessResult};

use sha2::{Digest, Sha256};

use lattice_base::runtime::canonical_json;

pub const COMPACTION_TRIGGER_PCT: u32 = 75;
pub const COMPACTION_TARGET_PCT: u32 = 40;

#[derive(Debug, Clone, PartialEq)]
pub struct CompiledPrompt {
    pub messages: Vec<ChatMessage>,
    pub stable_prefix_messages: usize,
    pub static_session_hash: String,
    pub prefix_hash: String,
    pub compacted: bool,
}

pub struct PromptCompiler;

impl PromptCompiler {
    pub fn compile(mut segments: Vec<PromptSegment>) -> HarnessResult<Vec<ChatMessage>> {
        order_segments(&mut segments)?;
        Ok(into_messages(segments))
    }

    pub fn compile_with_report(mut segments: Vec<PromptSegment>) -> HarnessResult<CompiledPrompt> {
        order_segments(&mut segments)?;
        let stable_prefix_messages =
            segments.partition_point(|segment| segment.stability < Stability::TurnVolatile);
        let stable_prefix = &segments[..stable_prefix_messages];
        let session_len =
            stable_prefix.partition_point(|segment| segment.stability <= Stability::SessionStable);
        let (session, remaining) = stable_prefix.split_at(session_len);
        let mut hasher = Sha256::new();
        hash_segments(&mut hasher, session);
        let static_session_hash = lattice_base::runtime::hex_lower(&hasher.clone().finalize());
        hash_segments(&mut hasher, remaining);
        let prefix_hash = lattice_base::runtime::hex_lower(&hasher.finalize());
        Ok(CompiledPrompt {
            messages: into_messages(segments),
            stable_prefix_messages,
            static_session_hash,
            prefix_hash,
            compacted: false,
        })
    }

    pub fn canonical_tool_specs(tools: &[ToolSpec]) -> String {
        let mut sorted: Vec<&ToolSpec> = tools.iter().collect();
        sorted.sort_by(|left, right| left.name.cmp(&right.name));
        let mut out = String::from("[");
        for (index, tool) in sorted.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let spec = serde_json::json!({
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters,
            });
            out.push_str(&canonical_json(&spec));
        }
        out.push(']');
        out
    }

    pub fn build_chat_segments(
        system_policy: &str,
        citation_instruction: Option<&str>,
        history: &[(Role, String)],
        retrieval_context: Option<&str>,
        user_message: &str,
    ) -> Vec<PromptSegment> {
        let mut segments = Vec::with_capacity(history.len() + 3);
        let static_system = match citation_instruction.filter(|s| !s.trim().is_empty()) {
            Some(citation) => format!("{system_policy}\n\n{citation}"),
            None => system_policy.to_string(),
        };
        if !static_system.is_empty() {
            segments.push(PromptSegment {
                category: ContextCategory::SystemPolicy,
                stability: Stability::Static,
                message: ChatMessage::text(Role::System, static_system),
            });
        }
        for (role, text) in history {
            segments.push(PromptSegment {
                category: ContextCategory::History,
                stability: Stability::History,
                message: ChatMessage::text(*role, text.clone()),
            });
        }
        let turn_text = match retrieval_context.filter(|ctx| !ctx.trim().is_empty()) {
            Some(ctx) => format!("Context:\n{ctx}\n\n{user_message}"),
            None => user_message.to_string(),
        };
        segments.push(PromptSegment {
            category: ContextCategory::UserTurn,
            stability: Stability::Turn,
            message: ChatMessage::text(Role::User, turn_text),
        });
        segments
    }

    pub fn build_agent_step_segments(
        policy: &str,
        tools: &[ToolSpec],
        session: &str,
        history_steps: &[(Role, String)],
        volatile_tail: &str,
    ) -> Vec<PromptSegment> {
        let mut segments = Vec::with_capacity(history_steps.len() + 4);
        segments.push(PromptSegment {
            category: ContextCategory::SystemPolicy,
            stability: Stability::Static,
            message: ChatMessage::text(Role::System, policy),
        });
        if !tools.is_empty() {
            segments.push(PromptSegment {
                category: ContextCategory::ToolSchemas,
                stability: Stability::Static,
                message: ChatMessage::text(Role::System, Self::canonical_tool_specs(tools)),
            });
        }
        if !session.is_empty() {
            segments.push(PromptSegment {
                category: ContextCategory::ProceduralMemory,
                stability: Stability::SessionStable,
                message: ChatMessage::text(Role::System, session),
            });
        }
        for (role, text) in history_steps {
            let category = match role {
                Role::Tool => ContextCategory::ToolResults,
                _ => ContextCategory::History,
            };
            segments.push(PromptSegment {
                category,
                stability: Stability::History,
                message: ChatMessage::text(*role, text.clone()),
            });
        }
        segments.push(PromptSegment {
            category: ContextCategory::UserTurn,
            stability: Stability::TurnVolatile,
            message: ChatMessage::text(Role::User, volatile_tail),
        });
        segments
    }

    pub fn compact_history_if_needed(
        segments: Vec<PromptSegment>,
        context_window: u32,
        counter: &dyn TokenCounter,
        summarize: impl FnOnce(&[ChatMessage]) -> String,
    ) -> (Vec<PromptSegment>, bool) {
        if context_window == 0 {
            return (segments, false);
        }
        let total = total_tokens(&segments, counter);
        let trigger = u64::from(context_window) * u64::from(COMPACTION_TRIGGER_PCT) / 100;
        if u64::from(total) < trigger {
            return (segments, false);
        }
        let target = u64::from(context_window) * u64::from(COMPACTION_TARGET_PCT) / 100;
        let mut static_part = Vec::new();
        let mut session_part = Vec::new();
        let mut history_part = Vec::new();
        let mut tail_part = Vec::new();
        for segment in segments {
            match segment.stability {
                Stability::Static => static_part.push(segment),
                Stability::SessionStable => session_part.push(segment),
                Stability::History => history_part.push(segment),
                Stability::Turn | Stability::TurnVolatile => tail_part.push(segment),
            }
        }
        if history_part.len() < 2 {
            let mut restored = static_part;
            restored.extend(session_part);
            restored.extend(history_part);
            restored.extend(tail_part);
            return (restored, false);
        }
        let mut drop_count = history_part.len() / 2;
        while drop_count < history_part.len() - 1 {
            let remaining_tokens = total_tokens(&static_part, counter)
                + total_tokens(&session_part, counter)
                + total_tokens(&history_part[drop_count..], counter)
                + total_tokens(&tail_part, counter);
            if u64::from(remaining_tokens) <= target {
                break;
            }
            drop_count += 1;
        }
        let dropped_messages: Vec<ChatMessage> = history_part
            .drain(..drop_count)
            .map(|segment| segment.message)
            .collect();
        let summary = summarize(&dropped_messages);
        if !summary.trim().is_empty() {
            session_part.push(PromptSegment {
                category: ContextCategory::Scratchpad,
                stability: Stability::SessionStable,
                message: ChatMessage::text(Role::System, summary),
            });
        }
        let mut compacted = static_part;
        compacted.extend(session_part);
        compacted.extend(history_part);
        compacted.extend(tail_part);
        (compacted, true)
    }
}

fn order_segments(segments: &mut [PromptSegment]) -> HarnessResult<()> {
    if !segments.is_sorted_by_key(|segment| segment.stability) {
        if cfg!(debug_assertions) {
            return Err(HarnessError::invalid(
                "prompt segments violate stability order",
            ));
        }
        eprintln!("lattice: restoring prompt stability order");
        segments.sort_by_key(|segment| segment.stability);
    }
    Ok(())
}

fn into_messages(segments: Vec<PromptSegment>) -> Vec<ChatMessage> {
    segments
        .into_iter()
        .map(|segment| segment.message)
        .collect()
}

fn hash_segments(hasher: &mut Sha256, segments: &[PromptSegment]) {
    for segment in segments {
        hasher.update(segment_fingerprint_part(segment).as_bytes());
        hasher.update([0]);
    }
}

fn segment_fingerprint_part(segment: &PromptSegment) -> String {
    format!(
        "{:?}|{:?}|{:?}|{}",
        segment.stability,
        segment.category,
        segment.message.role,
        segment.message.joined_text()
    )
}

fn total_tokens(segments: &[PromptSegment], counter: &dyn TokenCounter) -> u32 {
    segments
        .iter()
        .map(|segment| counter.count(&segment.message.joined_text()))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_base::runtime::sha256_hex;
    use serde_json::json;

    struct WordCounter;

    impl TokenCounter for WordCounter {
        fn count(&self, text: &str) -> u32 {
            u32::try_from(text.split_whitespace().count()).unwrap_or(u32::MAX)
        }
    }

    #[test]
    fn plain_and_reported_compilation_agree_with_persisted_prefix_hashes() {
        let segments = [
            (Stability::Static, "policy"),
            (Stability::SessionStable, "session"),
            (Stability::History, "history"),
            (Stability::Turn, "turn"),
            (Stability::TurnVolatile, "tail"),
        ]
        .map(|(stability, text)| PromptSegment {
            stability,
            category: ContextCategory::History,
            message: ChatMessage::text(Role::User, text),
        });
        let parts = [
            "Static|History|User|policy",
            "SessionStable|History|User|session",
            "History|History|User|history",
            "Turn|History|User|turn",
        ];
        for start in 0..=segments.len() {
            for end in start..=segments.len() {
                let input = &segments[start..end];
                let report = PromptCompiler::compile_with_report(input.to_vec()).expect("ordered");
                let messages = PromptCompiler::compile(input.to_vec()).expect("ordered");
                assert_eq!(messages, report.messages);
                let stable = &parts[start.min(4)..end.min(4)];
                let session = &parts[start.min(2)..end.min(2)];
                assert_eq!(report.stable_prefix_messages, stable.len());
                assert_eq!(report.static_session_hash, sha256_hex(session));
                assert_eq!(report.prefix_hash, sha256_hex(stable));
            }
        }
    }

    #[test]
    fn invalid_order_fails_in_debug_or_is_stably_repaired_in_release() {
        let segments = [
            (Stability::TurnVolatile, "tail"),
            (Stability::History, "one"),
            (Stability::History, "two"),
        ]
        .map(|(stability, text)| PromptSegment {
            category: ContextCategory::History,
            stability,
            message: ChatMessage::text(Role::User, text),
        });
        let result = PromptCompiler::compile(segments.into());
        if cfg!(debug_assertions) {
            assert!(result.is_err());
        } else {
            assert_eq!(
                result
                    .unwrap()
                    .iter()
                    .map(ChatMessage::joined_text)
                    .collect::<Vec<_>>(),
                ["one", "two", "tail"]
            );
        }
    }

    #[test]
    fn agent_steps_keep_exact_non_volatile_prefix_across_changing_tail_hints() {
        let tools = vec![
            ToolSpec {
                name: "write_file".into(),
                description: "Create a file".into(),
                parameters: json!({"type": "object", "properties": {"path": {"type": "string"}, "content": {"type": "string"}}}),
            },
            ToolSpec {
                name: "read_file".into(),
                description: "Read a file".into(),
                parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            },
        ];
        let mut history: Vec<(Role, String)> = Vec::new();
        let mut prev: Option<CompiledPrompt> = None;
        for step in 1..=5 {
            let tail = format!(
                "Execute the next step.\nFiles written: step-{step}.txt\nCorrections: hint-{step}\nBudget left: {}",
                10 - step
            );
            let segments = PromptCompiler::build_agent_step_segments(
                "You are an autonomous agent.",
                &tools,
                "Workspace: /tmp/ws\nRequest: build summary\nPLAN v1: [\"read\", \"write\"]",
                &history,
                &tail,
            );
            let compiled = PromptCompiler::compile_with_report(segments).expect("compile");
            if let Some(previous) = prev {
                assert_eq!(compiled.static_session_hash, previous.static_session_hash);
                let prev_prefix = &previous.messages[..previous.stable_prefix_messages];
                assert!(
                    compiled.messages.len() >= prev_prefix.len(),
                    "step {step} shrank below previous prefix"
                );
                assert_eq!(
                    &compiled.messages[..prev_prefix.len()],
                    prev_prefix,
                    "step {step} broke exact prefix stability"
                );
            }
            history.push((
                Role::Assistant,
                format!("{{\"action\":\"read_file\",\"args\":{{\"path\":\"f{step}.txt\"}}}}"),
            ));
            history.push((Role::Tool, format!("{{\"ok\":true,\"step\":{step}}}")));
            if step == 3 {
                history.push((
                    Role::User,
                    "PLAN v2: [\"read\", \"verify\", \"write\"]".into(),
                ));
            }
            prev = Some(compiled);
        }
    }

    #[test]
    fn canonical_tool_specs_are_order_and_key_invariant() {
        let a = vec![
            ToolSpec {
                name: "zeta".into(),
                description: "z".into(),
                parameters: json!({"b": 2, "a": 1}),
            },
            ToolSpec {
                name: "alpha".into(),
                description: "a".into(),
                parameters: json!({"y": true, "x": false}),
            },
        ];
        let b = vec![
            ToolSpec {
                name: "alpha".into(),
                description: "a".into(),
                parameters: json!({"x": false, "y": true}),
            },
            ToolSpec {
                name: "zeta".into(),
                description: "z".into(),
                parameters: json!({"a": 1, "b": 2}),
            },
        ];
        assert_eq!(
            PromptCompiler::canonical_tool_specs(&a),
            PromptCompiler::canonical_tool_specs(&b)
        );
    }

    #[test]
    fn multi_turn_chat_keeps_static_system_and_prior_history_prefix_stable() {
        let mut history: Vec<(Role, String)> = Vec::new();
        let mut first_static_hash = String::new();
        let mut prev_history_len = 0usize;
        let mut prev_messages: Vec<ChatMessage> = Vec::new();
        for turn in 1..=10 {
            let retrieval = format!("[1] Retrieved chunk unique to turn {turn}");
            let question = format!("Question {turn}?");
            let segments = PromptCompiler::build_chat_segments(
                "You are Lattice AI.",
                Some("Cite sources inline as [1], [2]."),
                &history,
                Some(&retrieval),
                &question,
            );
            let compiled = PromptCompiler::compile_with_report(segments).expect("compile");
            if turn == 1 {
                first_static_hash = compiled.static_session_hash.clone();
            } else {
                assert_eq!(compiled.static_session_hash, first_static_hash);
                assert_eq!(
                    &compiled.messages[..prev_history_len + 1],
                    &prev_messages[..prev_history_len + 1]
                );
            }
            prev_history_len = history.len();
            prev_messages = compiled.messages;
            history.push((Role::User, question));
            history.push((Role::Assistant, format!("Answer {turn} [1].")));
        }
    }

    #[test]
    fn checkpoint_compaction_triggers_at_75_percent_with_40_percent_hysteresis() {
        let counter = WordCounter;
        let history: Vec<(Role, String)> = (0..12)
            .map(|i| (Role::Assistant, format!("step {i}: {}", "word ".repeat(30))))
            .collect();
        let segments = PromptCompiler::build_agent_step_segments(
            "policy",
            &[],
            "session",
            &history,
            "next step",
        );
        let before = total_tokens(&segments, &counter);
        let (untouched, did_compact) = PromptCompiler::compact_history_if_needed(
            segments.clone(),
            before * 2,
            &counter,
            |_| "summary".into(),
        );
        assert!(!did_compact);
        assert_eq!(untouched.len(), segments.len());

        let window = (before as f64 / 0.80) as u32;
        let (compacted, did_compact) =
            PromptCompiler::compact_history_if_needed(segments, window, &counter, |dropped| {
                format!("Compacted {} messages", dropped.len())
            });
        assert!(did_compact);
        let after = total_tokens(&compacted, &counter);
        assert!(after < before);
        assert!(PromptCompiler::compile(compacted).is_ok());
    }
}
