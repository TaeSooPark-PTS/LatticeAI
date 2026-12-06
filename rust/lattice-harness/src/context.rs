use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use lattice_harness_api::context::{
    AssembledPrompt, BudgetPolicy, CategoryBudget, CategoryUsage, ContextCategory, ContextSegment,
    Stability, TokenCounter,
};
use lattice_harness_api::model::{ChatMessage, Role};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::compaction::fit_prefix;
use lattice_base::runtime::sha256_hex;

const MIN_TRUNCATED_TOKENS: u32 = 48;
const TRUNCATION_MARKER: &str = "\n[...truncated]";

const MANDATORY: [ContextCategory; 2] = [ContextCategory::SystemPolicy, ContextCategory::UserTurn];

const STABLE_ORDER: [ContextCategory; 5] = [
    ContextCategory::SystemPolicy,
    ContextCategory::ToolSchemas,
    ContextCategory::ProceduralMemory,
    ContextCategory::RepoMap,
    ContextCategory::SemanticMemory,
];

const TAIL_ORDER: [ContextCategory; 4] = [
    ContextCategory::EpisodicMemory,
    ContextCategory::Retrieval,
    ContextCategory::ToolResults,
    ContextCategory::Scratchpad,
];

const REDISTRIBUTION: [ContextCategory; 9] = [
    ContextCategory::Retrieval,
    ContextCategory::History,
    ContextCategory::ToolResults,
    ContextCategory::RepoMap,
    ContextCategory::SemanticMemory,
    ContextCategory::EpisodicMemory,
    ContextCategory::ProceduralMemory,
    ContextCategory::ToolSchemas,
    ContextCategory::Scratchpad,
];

#[derive(Debug, Clone, Copy, Default)]
pub struct HeuristicTokenCounter;

impl TokenCounter for HeuristicTokenCounter {
    fn count(&self, text: &str) -> u32 {
        let mut quarters: u64 = 0;
        for ch in text.chars() {
            quarters += match ch {
                ' ' | '\r' => 0,
                '\t' => 1,
                '\n' => 2,
                _ if ch.is_ascii_alphanumeric() => 1,
                _ if ch.is_ascii() => 4,
                _ if ch.is_whitespace() => 0,
                _ if (ch as u32) >= 0x1100 => 4,
                _ if ch.is_alphanumeric() => 2,
                _ => 4,
            };
        }
        quarters.div_ceil(4) as u32
    }
}

pub fn default_budget(context_window: u32, reserved_output: u32) -> BudgetPolicy {
    let entry = |category, weight, min_tokens| CategoryBudget {
        category,
        weight,
        min_tokens,
        max_tokens: 0,
    };
    BudgetPolicy {
        context_window,
        reserved_output,
        safety_margin: (context_window / 32).clamp(64, 1024),
        per_message_overhead: 4,
        compaction_threshold: 0.85,
        categories: vec![
            entry(ContextCategory::SystemPolicy, 0.0, 0),
            entry(ContextCategory::ToolSchemas, 0.14, 256),
            entry(ContextCategory::ProceduralMemory, 0.05, 0),
            entry(ContextCategory::RepoMap, 0.10, 0),
            entry(ContextCategory::SemanticMemory, 0.06, 0),
            entry(ContextCategory::EpisodicMemory, 0.05, 0),
            entry(ContextCategory::Retrieval, 0.25, 0),
            entry(ContextCategory::History, 0.25, 512),
            entry(ContextCategory::ToolResults, 0.07, 0),
            entry(ContextCategory::Scratchpad, 0.03, 0),
            entry(ContextCategory::UserTurn, 0.0, 0),
        ],
    }
}

#[derive(Debug, Clone, Default)]
pub struct PromptInput {
    pub segments: Vec<ContextSegment>,
    pub history: Vec<ChatMessage>,
    pub pinned_history: Vec<usize>,
}

struct Measured {
    segment: ContextSegment,
    tokens: u32,
    index: usize,
}

struct Selection {
    kept: Vec<Measured>,
    used: u32,
    dropped: u32,
}

pub struct PromptBuilder {
    counter: Arc<dyn TokenCounter>,
    policy: BudgetPolicy,
}

fn is_stable(item: &Measured) -> bool {
    matches!(
        item.segment.stability,
        Stability::Static | Stability::SessionStable
    )
}

fn by_relevance(left: &Measured, right: &Measured) -> Ordering {
    right
        .segment
        .relevance
        .partial_cmp(&left.segment.relevance)
        .unwrap_or(Ordering::Equal)
        .then(left.index.cmp(&right.index))
}

fn selection_order(left: &Measured, right: &Measured) -> Ordering {
    let left_stable = is_stable(left);
    let right_stable = is_stable(right);
    right_stable
        .cmp(&left_stable)
        .then(right.segment.priority.cmp(&left.segment.priority))
        .then_with(|| {
            if left_stable && right_stable {
                left.segment
                    .source
                    .cmp(&right.segment.source)
                    .then(left.index.cmp(&right.index))
            } else {
                by_relevance(left, right)
            }
        })
}

fn edge_order(mut items: Vec<Measured>) -> Vec<Measured> {
    items.sort_by(by_relevance);
    let mut front: Vec<Measured> = Vec::new();
    let mut back: Vec<Measured> = Vec::new();
    for (position, item) in items.into_iter().enumerate() {
        if position % 2 == 0 {
            front.push(item);
        } else {
            back.push(item);
        }
    }
    back.reverse();
    front.extend(back);
    front
}

fn push_section(
    buffer: &mut String,
    last: &mut Option<ContextCategory>,
    category: ContextCategory,
    text: &str,
) {
    if *last == Some(category) {
        buffer.push('\n');
    } else {
        if !buffer.is_empty() {
            buffer.push_str("\n\n");
        }
        if category != ContextCategory::SystemPolicy {
            buffer.push_str("## ");
            buffer.push_str(category.label());
            buffer.push('\n');
        }
        *last = Some(category);
    }
    buffer.push_str(text.trim_end());
}

impl PromptBuilder {
    pub fn new(counter: Arc<dyn TokenCounter>, policy: BudgetPolicy) -> Self {
        Self { counter, policy }
    }

    pub fn policy(&self) -> &BudgetPolicy {
        &self.policy
    }

    fn budget_for(&self, category: ContextCategory) -> Option<&CategoryBudget> {
        self.policy
            .categories
            .iter()
            .find(|budget| budget.category == category)
    }

    fn cap(&self, category: ContextCategory, demand: &BTreeMap<ContextCategory, u32>) -> u32 {
        let need = demand.get(&category).copied().unwrap_or(0);
        match self.budget_for(category) {
            Some(budget) if budget.max_tokens > 0 => need.min(budget.max_tokens),
            _ => need,
        }
    }

    fn allocate(
        &self,
        available: u32,
        demand: &BTreeMap<ContextCategory, u32>,
    ) -> HarnessResult<BTreeMap<ContextCategory, u32>> {
        let mut allotted: BTreeMap<ContextCategory, u32> = BTreeMap::new();
        let mut remaining = available;
        for category in MANDATORY {
            let need = demand.get(&category).copied().unwrap_or(0);
            if need > remaining {
                return Err(HarnessError::BudgetExceeded {
                    budget: format!("context:{}", category.label()),
                    limit: remaining as u64,
                    requested: need as u64,
                });
            }
            allotted.insert(category, need);
            remaining -= need;
        }
        let flexible: Vec<ContextCategory> = ContextCategory::ALL
            .into_iter()
            .filter(|category| !MANDATORY.contains(category))
            .collect();
        for category in &flexible {
            let floor = self
                .budget_for(*category)
                .map(|budget| budget.min_tokens)
                .unwrap_or(0)
                .min(self.cap(*category, demand))
                .min(remaining);
            allotted.insert(*category, floor);
            remaining -= floor;
        }
        let headroom = |category: ContextCategory, allotted: &BTreeMap<ContextCategory, u32>| {
            self.cap(category, demand)
                .saturating_sub(allotted.get(&category).copied().unwrap_or(0))
        };
        let weight_total: f64 = flexible
            .iter()
            .filter(|category| headroom(**category, &allotted) > 0)
            .filter_map(|category| self.budget_for(*category))
            .map(|budget| budget.weight.max(0.0) as f64)
            .sum();
        let pool = remaining as f64;
        if weight_total > 0.0 {
            for category in &flexible {
                let room = headroom(*category, &allotted);
                if room == 0 {
                    continue;
                }
                let weight = self
                    .budget_for(*category)
                    .map(|budget| budget.weight.max(0.0) as f64)
                    .unwrap_or(0.0);
                let share = (pool * weight / weight_total).floor() as u32;
                let extra = share.min(room).min(remaining);
                *allotted.entry(*category).or_insert(0) += extra;
                remaining -= extra;
            }
        }
        for category in REDISTRIBUTION {
            let extra = headroom(category, &allotted).min(remaining);
            *allotted.entry(category).or_insert(0) += extra;
            remaining -= extra;
        }
        Ok(allotted)
    }

    fn truncate(&self, text: &str, max_tokens: u32) -> String {
        let budget = max_tokens.saturating_sub(self.counter.count(TRUNCATION_MARKER));
        let mut out = fit_prefix(&*self.counter, text, budget).to_string();
        out.push_str(TRUNCATION_MARKER);
        out
    }

    fn select(
        &self,
        mut items: Vec<Measured>,
        allotted: u32,
        dropped: &mut Vec<String>,
    ) -> Selection {
        items.sort_by(selection_order);
        let mut selection = Selection {
            kept: Vec::new(),
            used: 0,
            dropped: 0,
        };
        for mut item in items {
            if selection.used + item.tokens <= allotted {
                selection.used += item.tokens;
                selection.kept.push(item);
                continue;
            }
            let room = allotted.saturating_sub(selection.used);
            if item.segment.compressible && room >= MIN_TRUNCATED_TOKENS {
                item.segment.text = self.truncate(&item.segment.text, room);
                item.tokens = self.counter.count(&item.segment.text);
                if selection.used + item.tokens <= allotted {
                    selection.used += item.tokens;
                    selection.kept.push(item);
                    continue;
                }
            }
            dropped.push(item.segment.source.clone());
            selection.dropped += 1;
        }
        selection
    }

    pub fn build(&self, input: PromptInput) -> HarnessResult<AssembledPrompt> {
        let policy = &self.policy;
        let reserved = policy.reserved_output.saturating_add(policy.safety_margin);
        if policy.context_window <= reserved {
            return Err(HarnessError::BudgetExceeded {
                budget: "context_window".to_string(),
                limit: policy.context_window as u64,
                requested: reserved as u64,
            });
        }
        let available = policy.context_window - reserved;
        let overhead = policy.per_message_overhead;

        let mut by_category: BTreeMap<ContextCategory, Vec<Measured>> = BTreeMap::new();
        for (index, segment) in input.segments.into_iter().enumerate() {
            if segment.text.trim().is_empty() || segment.category == ContextCategory::History {
                continue;
            }
            let tokens = self.counter.count(&segment.text);
            by_category
                .entry(segment.category)
                .or_default()
                .push(Measured {
                    segment,
                    tokens,
                    index,
                });
        }
        let history = input.history;
        let history_tokens: Vec<u32> = history
            .iter()
            .map(|message| self.counter.count(&message.joined_text()) + overhead)
            .collect();
        let mut demand: BTreeMap<ContextCategory, u32> = by_category
            .iter()
            .map(|(category, items)| (*category, items.iter().map(|item| item.tokens).sum::<u32>()))
            .collect();
        demand.insert(ContextCategory::History, history_tokens.iter().sum::<u32>());
        let allotted = self.allocate(available, &demand)?;

        let mut usage: Vec<CategoryUsage> = Vec::new();
        let mut dropped_sources: Vec<String> = Vec::new();
        let mut selected: BTreeMap<ContextCategory, Vec<Measured>> = BTreeMap::new();
        for (category, items) in by_category {
            let allot = allotted.get(&category).copied().unwrap_or(0);
            let selection = self.select(items, allot, &mut dropped_sources);
            usage.push(CategoryUsage {
                category,
                demanded: demand.get(&category).copied().unwrap_or(0),
                allotted: allot,
                used: selection.used,
                dropped_segments: selection.dropped,
            });
            selected.insert(category, selection.kept);
        }

        let mut static_text = String::new();
        let mut session_text = String::new();
        let mut static_last: Option<ContextCategory> = None;
        let mut session_last: Option<ContextCategory> = None;
        let mut tail_items: Vec<Measured> = Vec::new();
        for category in STABLE_ORDER {
            for item in selected.remove(&category).unwrap_or_default() {
                match item.segment.stability {
                    Stability::Static => push_section(
                        &mut static_text,
                        &mut static_last,
                        category,
                        &item.segment.text,
                    ),
                    Stability::SessionStable => push_section(
                        &mut session_text,
                        &mut session_last,
                        category,
                        &item.segment.text,
                    ),
                    Stability::History | Stability::Turn | Stability::TurnVolatile => {
                        tail_items.push(item)
                    }
                }
            }
        }
        let mut messages: Vec<ChatMessage> = Vec::new();
        for text in [&static_text, &session_text] {
            if !text.is_empty() {
                let mut message = ChatMessage::text(Role::System, text.clone());
                message.cache_breakpoint = true;
                messages.push(message);
            }
        }
        let stable_prefix_messages = messages.len();
        let prefix_hash = sha256_hex(&[static_text.as_str(), session_text.as_str()]);

        let history_allot = allotted
            .get(&ContextCategory::History)
            .copied()
            .unwrap_or(0);
        let pinned: BTreeSet<usize> = input
            .pinned_history
            .iter()
            .copied()
            .filter(|index| *index < history.len())
            .collect();
        let mut keep = vec![false; history.len()];
        let mut history_used = 0u32;
        for index in &pinned {
            keep[*index] = true;
            history_used += history_tokens[*index];
        }
        let mut cut = false;
        for index in (0..history.len()).rev() {
            if keep[index] || cut {
                continue;
            }
            if history_used + history_tokens[index] <= history_allot {
                keep[index] = true;
                history_used += history_tokens[index];
            } else {
                cut = true;
            }
        }
        for index in 0..history.len() {
            let orphan = keep[index]
                && !pinned.contains(&index)
                && history[index].role == Role::Tool
                && (index == 0 || !keep[index - 1]);
            if orphan {
                keep[index] = false;
                history_used -= history_tokens[index];
            }
        }
        let dropped_history_messages = keep.iter().filter(|kept| !**kept).count();
        usage.push(CategoryUsage {
            category: ContextCategory::History,
            demanded: demand.get(&ContextCategory::History).copied().unwrap_or(0),
            allotted: history_allot,
            used: history_used,
            dropped_segments: dropped_history_messages as u32,
        });
        let history_start = messages.len();
        for (index, message) in history.into_iter().enumerate() {
            if keep[index] {
                let mut message = message;
                message.cache_breakpoint = false;
                messages.push(message);
            }
        }
        if messages.len() > history_start {
            if let Some(last) = messages.last_mut() {
                last.cache_breakpoint = true;
            }
        }

        let mut context_text = String::new();
        let mut context_last: Option<ContextCategory> = None;
        tail_items.sort_by_key(|item| item.index);
        for item in &tail_items {
            push_section(
                &mut context_text,
                &mut context_last,
                item.segment.category,
                &item.segment.text,
            );
        }
        for category in TAIL_ORDER {
            let mut items = selected.remove(&category).unwrap_or_default();
            if category == ContextCategory::Retrieval {
                items = edge_order(items);
            } else {
                items.sort_by_key(|item| item.index);
            }
            for item in &items {
                push_section(
                    &mut context_text,
                    &mut context_last,
                    category,
                    &item.segment.text,
                );
            }
        }
        let mut user_items = selected
            .remove(&ContextCategory::UserTurn)
            .unwrap_or_default();
        user_items.sort_by_key(|item| item.index);
        let user_text = user_items
            .iter()
            .map(|item| item.segment.text.trim())
            .collect::<Vec<&str>>()
            .join("\n\n");
        let tail = if context_text.is_empty() {
            user_text
        } else if user_text.is_empty() {
            context_text
        } else {
            format!(
                "{context_text}\n\n## {}\n{user_text}",
                ContextCategory::UserTurn.label()
            )
        };
        if !tail.is_empty() {
            messages.push(ChatMessage::text(Role::User, tail));
        }

        let total_tokens: u32 = messages
            .iter()
            .map(|message| self.counter.count(&message.joined_text()) + overhead)
            .sum();
        let ceiling = available.saturating_add(policy.safety_margin);
        if total_tokens > ceiling {
            return Err(HarnessError::BudgetExceeded {
                budget: "prompt".to_string(),
                limit: ceiling as u64,
                requested: total_tokens as u64,
            });
        }
        usage.sort_by_key(|entry| entry.category);
        let fill = total_tokens as f32 / available.max(1) as f32;
        Ok(AssembledPrompt {
            messages,
            stable_prefix_messages,
            prefix_hash,
            total_tokens,
            available_tokens: available,
            usage,
            dropped_sources,
            dropped_history_messages,
            compaction_recommended: dropped_history_messages > 0
                || fill >= policy.compaction_threshold,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::ids::ToolCallId;

    fn builder(window: u32) -> PromptBuilder {
        PromptBuilder::new(Arc::new(HeuristicTokenCounter), default_budget(window, 256))
    }

    fn base_segments() -> Vec<ContextSegment> {
        vec![
            ContextSegment::new(
                ContextCategory::SystemPolicy,
                Stability::Static,
                "system",
                "You are a careful local assistant.",
            ),
            ContextSegment::new(
                ContextCategory::SemanticMemory,
                Stability::SessionStable,
                "memory:b",
                "The project uses Rust.",
            ),
            ContextSegment::new(
                ContextCategory::SemanticMemory,
                Stability::SessionStable,
                "memory:a",
                "The user prefers short answers.",
            ),
        ]
    }

    fn retrieval(source: &str, relevance: f32) -> ContextSegment {
        ContextSegment::new(
            ContextCategory::Retrieval,
            Stability::TurnVolatile,
            source,
            format!("chunk {source}"),
        )
        .with_relevance(relevance)
    }

    #[test]
    fn the_stable_prefix_survives_volatile_changes() {
        let mut first = base_segments();
        first.push(retrieval("r1", 0.9));
        first.push(ContextSegment::new(
            ContextCategory::UserTurn,
            Stability::TurnVolatile,
            "task",
            "First question",
        ));
        let mut second = base_segments();
        second.reverse();
        second.push(retrieval("r2", 0.1));
        second.push(ContextSegment::new(
            ContextCategory::UserTurn,
            Stability::TurnVolatile,
            "task",
            "A different question",
        ));
        let one = builder(4096)
            .build(PromptInput {
                segments: first,
                ..PromptInput::default()
            })
            .expect("first");
        let two = builder(4096)
            .build(PromptInput {
                segments: second,
                ..PromptInput::default()
            })
            .expect("second");
        assert_eq!(one.stable_prefix_messages, 2);
        assert_eq!(one.prefix_hash, two.prefix_hash);
        assert_eq!(one.messages[..2], two.messages[..2]);
        assert!(one.messages[1].joined_text().starts_with(
            "## Known facts\nThe user prefers short answers.\nThe project uses Rust."
        ));
        assert!(one.messages[2].joined_text().ends_with("First question"));
        assert!(one.messages[0].cache_breakpoint && one.messages[1].cache_breakpoint);
    }

    #[test]
    fn retrieval_puts_the_best_chunks_at_the_edges() {
        let mut segments = base_segments();
        for (source, relevance) in [("c", 0.3), ("a", 0.9), ("d", 0.1), ("b", 0.6)] {
            segments.push(retrieval(source, relevance));
        }
        let prompt = builder(4096)
            .build(PromptInput {
                segments,
                ..PromptInput::default()
            })
            .expect("prompt");
        let tail = prompt.messages.last().expect("tail").joined_text();
        let order: Vec<usize> = ["chunk a", "chunk c", "chunk d", "chunk b"]
            .iter()
            .map(|needle| tail.find(needle).expect("present"))
            .collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{tail}");
    }

    #[test]
    fn old_history_is_dropped_without_orphaning_tool_results() {
        let filler = "word ".repeat(400);
        let mut history = vec![ChatMessage::text(Role::User, "the original task")];
        for step in 0..12 {
            history.push(ChatMessage::text(
                Role::Assistant,
                format!("step {step} {filler}"),
            ));
            history.push(ChatMessage::tool_result(
                ToolCallId::new(format!("c{step}")),
                format!("result {step} {filler}"),
                false,
            ));
        }
        let prompt = builder(4096)
            .build(PromptInput {
                segments: base_segments(),
                history,
                pinned_history: vec![0],
            })
            .expect("prompt");
        assert!(prompt.dropped_history_messages > 0);
        assert!(prompt.compaction_recommended);
        let kept = &prompt.messages[prompt.stable_prefix_messages..];
        assert_eq!(kept[0].joined_text(), "the original task");
        assert_ne!(kept[1].role, Role::Tool);
        assert!(kept.last().expect("last").cache_breakpoint);
        assert!(prompt.total_tokens <= prompt.available_tokens + 128);
    }

    #[test]
    fn an_oversized_request_is_an_error_not_a_silent_cut() {
        let segments = vec![ContextSegment::new(
            ContextCategory::UserTurn,
            Stability::TurnVolatile,
            "task",
            "word ".repeat(5000),
        )];
        let result = builder(2048).build(PromptInput {
            segments,
            ..PromptInput::default()
        });
        assert!(matches!(result, Err(HarnessError::BudgetExceeded { .. })));
    }

    #[test]
    fn compressible_segments_are_truncated_before_being_dropped() {
        let mut segments = base_segments();
        segments.push(
            ContextSegment::new(
                ContextCategory::RepoMap,
                Stability::SessionStable,
                "repo_map",
                "src/lib.rs fn main\n".repeat(2000),
            )
            .compressible(true),
        );
        let prompt = builder(2048)
            .build(PromptInput {
                segments,
                ..PromptInput::default()
            })
            .expect("prompt");
        assert!(prompt.dropped_sources.is_empty());
        assert!(prompt.messages[1].joined_text().contains("[...truncated]"));
    }
}
