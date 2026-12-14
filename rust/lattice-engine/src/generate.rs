use lattice_harness_api::model::SamplingParams;
use lattice_ipc_proto::engine::{EngineConstraint, EngineReply, EngineStopReason};

use crate::grammar::mask::GrammarMask;
use crate::runtime::EngineRuntime;
use crate::sampler::{SamplerChain, TokenMask};
use crate::sidecar::EngineState;

fn earliest_stop(text: &str, stops: &[String]) -> Option<usize> {
    stops
        .iter()
        .filter(|stop| !stop.is_empty())
        .filter_map(|stop| text.find(stop.as_str()))
        .min()
}

impl<R: EngineRuntime> EngineState<R> {
    pub(crate) fn generate(
        &mut self,
        seq_id: u64,
        sampling: SamplingParams,
        max_tokens: u32,
        stop: &[String],
        constraint: Option<&EngineConstraint>,
    ) -> Result<EngineReply, String> {
        let mut mask = match constraint {
            Some(constraint) => {
                let vocab = self.native_mut()?.vocab();
                Some(
                    GrammarMask::from_constraint(constraint, vocab)
                        .map_err(|err| err.to_string())?,
                )
            }
            None => None,
        };
        let mut chain = SamplerChain::from_params(sampling);
        let mut produced: Vec<u32> = Vec::new();
        let mut text = String::new();
        let stop_reason = loop {
            if produced.len() >= max_tokens as usize {
                break EngineStopReason::MaxTokens;
            }
            if mask
                .as_ref()
                .is_some_and(|mask| mask.is_complete() && !mask.can_continue())
            {
                break EngineStopReason::GrammarComplete;
            }
            let (logits, recent) = self.logits_for(seq_id)?;
            let mask_ref = mask.as_ref().map(|m| m as &dyn TokenMask);
            let token = chain
                .sample(&logits, &recent, mask_ref)
                .ok_or("no valid token available under the output constraint")?;
            let native = self.native_mut()?;
            if native.runtime.is_eog(token) {
                break EngineStopReason::EndOfGeneration;
            }
            let piece = native.runtime.token_piece(token)?;
            if let Some(mask) = mask.as_mut() {
                if !mask.advance(token) {
                    return Err(format!("token {token} violates the output constraint"));
                }
            }
            self.sequences
                .append(seq_id, &[token])
                .map_err(|err| err.to_string())?;
            produced.push(token);
            text.push_str(&piece);
            if let Some(cut) = earliest_stop(&text, stop) {
                text.truncate(cut);
                break EngineStopReason::StopSequence;
            }
        };
        let len = self
            .sequences
            .tokens(seq_id)
            .map_err(|err| err.to_string())?
            .len();
        Ok(EngineReply::Generated {
            seq_id,
            tokens: produced,
            text,
            len,
            stop_reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earliest_stop_ignores_empty_markers_and_picks_first_hit() {
        let stops = vec![String::new(), "END".into(), "\n\n".into()];
        assert_eq!(earliest_stop("abc\n\nEND", &stops), Some(3));
        assert_eq!(earliest_stop("abc", &stops), None);
    }
}
