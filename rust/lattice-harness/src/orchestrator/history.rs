use super::*;

impl Orchestrator {
    pub(super) async fn compact_history(
        &self,
        state: &mut RunState,
        recorder: &TrajectoryRecorder,
    ) -> bool {
        let Some(compactor) = &self.deps.compactor else {
            return false;
        };
        let length = state.transcript.len();
        if length <= KEEP_RECENT_MESSAGES + 1 {
            return false;
        }
        let mut cut = length - KEEP_RECENT_MESSAGES;
        while cut > 0 && state.transcript[cut].role == Role::Tool {
            cut -= 1;
        }
        let pinned: BTreeSet<usize> = state.pinned.iter().copied().collect();
        let victims: Vec<ChatMessage> = (0..cut)
            .filter(|index| !pinned.contains(index))
            .map(|index| state.transcript[index].clone())
            .collect();
        if victims.len() < 2 {
            return false;
        }
        let before: u32 = victims
            .iter()
            .map(|message| self.deps.counter.count(&message.joined_text()))
            .sum();
        let compacted = compactor
            .compact(CompactionRequest {
                messages: victims,
                target_tokens: (before / 4).max(128),
            })
            .await;
        let Ok(result) = compacted else {
            return false;
        };
        let mut rebuilt: Vec<ChatMessage> = Vec::new();
        let mut repinned: Vec<usize> = Vec::new();
        for (index, message) in state.transcript.iter().enumerate().take(cut) {
            if pinned.contains(&index) {
                repinned.push(rebuilt.len());
                rebuilt.push(message.clone());
            }
        }
        repinned.push(rebuilt.len());
        rebuilt.push(ChatMessage::text(
            Role::User,
            format!("Summary of earlier steps:\n{}", result.summary),
        ));
        for (index, message) in state.transcript.iter().enumerate().take(length).skip(cut) {
            if pinned.contains(&index) {
                repinned.push(rebuilt.len());
            }
            rebuilt.push(message.clone());
        }
        state.transcript = rebuilt;
        state.pinned = repinned;
        recorder.emit(TrajectoryEvent::Compaction {
            tokens_before: result.tokens_before,
            tokens_after: result.tokens_after,
        });
        true
    }

    pub(super) async fn assemble(
        &self,
        context: &StepContext<'_>,
        lane: &Lane,
        specs: &[ToolSpec],
        state: &mut RunState,
    ) -> HarnessResult<AssembledPrompt> {
        let mut segments: Vec<ContextSegment> = context.stable.to_vec();
        let protocol = protocol_text(lane.mode, specs);
        if !protocol.is_empty() {
            segments.push(
                ContextSegment::new(
                    ContextCategory::ToolSchemas,
                    Stability::SessionStable,
                    "tool_protocol",
                    protocol,
                )
                .with_priority(250),
            );
        }
        if state.first_turn {
            segments.extend(context.volatile.iter().cloned());
            segments.push(ContextSegment::new(
                ContextCategory::UserTurn,
                Stability::TurnVolatile,
                "task",
                context.request.task.clone(),
            ));
        }
        let builder = self.builder_for(lane);
        let mut assembled = builder.build(PromptInput {
            segments: segments.clone(),
            history: state.transcript.clone(),
            pinned_history: state.pinned.clone(),
        })?;
        if assembled.dropped_history_messages > 0
            && self.compact_history(state, context.recorder).await
        {
            assembled = builder.build(PromptInput {
                segments,
                history: state.transcript.clone(),
                pinned_history: state.pinned.clone(),
            })?;
        }
        if state.first_turn {
            if let Some(last) = assembled.messages.last() {
                if last.role == Role::User {
                    let mut frozen = last.clone();
                    frozen.cache_breakpoint = false;
                    state.pinned.push(state.transcript.len());
                    state.transcript.push(frozen);
                }
            }
            state.first_turn = false;
        }
        context.recorder.emit(TrajectoryEvent::PromptAssembled {
            prefix_hash: assembled.prefix_hash.clone(),
            total_tokens: assembled.total_tokens,
            stable_prefix_messages: assembled.stable_prefix_messages,
            dropped_history_messages: assembled.dropped_history_messages,
        });
        Ok(assembled)
    }
}
