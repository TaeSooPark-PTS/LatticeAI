use std::sync::Arc;

use lattice_harness_api::context::TokenCounter;
use lattice_harness_api::ids::RunId;
use lattice_harness_api::tool::{OutputSpool, ToolOutput};

pub fn fit_prefix<'a>(counter: &dyn TokenCounter, text: &'a str, max_tokens: u32) -> &'a str {
    if counter.count(text) <= max_tokens {
        return text;
    }
    let mut keep = text.chars().count();
    loop {
        keep = keep * 4 / 5;
        let end = text
            .char_indices()
            .nth(keep)
            .map(|(index, _)| index)
            .unwrap_or(text.len());
        let slice = &text[..end];
        if keep == 0 || counter.count(slice) <= max_tokens {
            return slice;
        }
    }
}

pub fn fit_suffix<'a>(counter: &dyn TokenCounter, text: &'a str, max_tokens: u32) -> &'a str {
    if counter.count(text) <= max_tokens {
        return text;
    }
    let total = text.chars().count();
    let mut keep = total;
    loop {
        keep = keep * 4 / 5;
        let start = text
            .char_indices()
            .nth(total - keep)
            .map(|(index, _)| index)
            .unwrap_or(text.len());
        let slice = &text[start..];
        if keep == 0 || counter.count(slice) <= max_tokens {
            return slice;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompactionLimits {
    pub head_ratio: f32,
    pub min_spool_bytes: usize,
}

impl Default for CompactionLimits {
    fn default() -> Self {
        Self {
            head_ratio: 0.6,
            min_spool_bytes: 1024,
        }
    }
}

pub struct OutputCompactor {
    counter: Arc<dyn TokenCounter>,
    spool: Option<Arc<dyn OutputSpool>>,
    limits: CompactionLimits,
}

impl OutputCompactor {
    pub fn new(counter: Arc<dyn TokenCounter>, spool: Option<Arc<dyn OutputSpool>>) -> Self {
        Self {
            counter,
            spool,
            limits: CompactionLimits::default(),
        }
    }

    pub fn with_limits(mut self, limits: CompactionLimits) -> Self {
        self.limits = limits;
        self
    }

    pub async fn compact(
        &self,
        run_id: &RunId,
        mut output: ToolOutput,
        max_tokens: u32,
    ) -> ToolOutput {
        if max_tokens == 0 || self.counter.count(&output.content) <= max_tokens {
            return output;
        }
        let original = std::mem::take(&mut output.content);
        output.original_bytes = original.len() as u64;
        let mut note = format!("{} bytes in total", original.len());
        if let Some(spool) = &self.spool {
            if original.len() >= self.limits.min_spool_bytes {
                let call_id = output.call_id.clone();
                let persisted = spool.persist(run_id, &call_id, &original).await;
                if let Ok(handle) = persisted {
                    note = format!("full output: handle {} at {}", handle.id, handle.path);
                    output.handles.push(handle);
                }
            }
        }
        let marker = format!("\n[... output truncated; {note} ...]\n");
        let body_budget = max_tokens.saturating_sub(self.counter.count(&marker));
        let head_budget = ((body_budget as f32) * self.limits.head_ratio.clamp(0.0, 1.0)) as u32;
        let tail_budget = body_budget.saturating_sub(head_budget);
        let head = fit_prefix(&*self.counter, &original, head_budget);
        let tail = fit_suffix(&*self.counter, &original[head.len()..], tail_budget);
        output.content = format!("{head}{marker}{tail}");
        output.truncated = true;
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::HeuristicTokenCounter;
    use crate::mock::MemorySpool;
    use lattice_harness_api::ids::ToolCallId;

    #[tokio::test]
    async fn short_output_is_untouched() {
        let compactor = OutputCompactor::new(Arc::new(HeuristicTokenCounter), None);
        let output = ToolOutput::text(ToolCallId::new("c1"), "small");
        let compacted = compactor
            .compact(&RunId::new("r"), output.clone(), 50)
            .await;
        assert_eq!(compacted, output);
    }

    #[tokio::test]
    async fn long_output_keeps_head_and_tail_and_spools_the_rest() {
        let spool = Arc::new(MemorySpool::default());
        let compactor = OutputCompactor::new(Arc::new(HeuristicTokenCounter), Some(spool.clone()));
        let body: String = (0..2000).map(|index| format!("line {index}\n")).collect();
        let output = ToolOutput::text(ToolCallId::new("c1"), body.clone());
        let compacted = compactor.compact(&RunId::new("r"), output, 200).await;
        assert!(compacted.truncated);
        assert_eq!(compacted.original_bytes, body.len() as u64);
        assert!(compacted.content.starts_with("line 0\n"));
        assert!(compacted.content.trim_end().ends_with("line 1999"));
        assert!(compacted.content.contains("output truncated"));
        assert_eq!(compacted.handles.len(), 1);
        assert_eq!(spool.stored(), vec![body]);
        assert!(HeuristicTokenCounter.count(&compacted.content) <= 200);
    }

    #[test]
    fn fitting_respects_character_boundaries() {
        let counter = HeuristicTokenCounter;
        let text = "αβγδεζηθικλμνξ".repeat(20);
        let head = fit_prefix(&counter, &text, 10);
        let tail = fit_suffix(&counter, &text, 10);
        assert!(counter.count(head) <= 10);
        assert!(counter.count(tail) <= 10);
        assert!(text.starts_with(head));
        assert!(text.ends_with(tail));
    }
}
