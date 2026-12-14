use std::sync::Arc;

use lattice_ipc_proto::engine::EngineConstraint;

use super::gbnf::{Grammar, GrammarError};
use super::matcher::GrammarMatcher;
use super::schema::json_schema_to_gbnf;
use crate::sampler::TokenMask;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VocabTable {
    pieces: Vec<String>,
    eog: Vec<bool>,
}

impl VocabTable {
    pub fn new(pieces: Vec<String>, eog: Vec<bool>) -> Self {
        Self { pieces, eog }
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn piece(&self, token: u32) -> Option<&str> {
        self.pieces.get(token as usize).map(String::as_str)
    }

    pub fn is_eog(&self, token: u32) -> bool {
        self.eog.get(token as usize).copied().unwrap_or(false)
    }
}

pub fn constraint_grammar(constraint: &EngineConstraint) -> Result<Grammar, GrammarError> {
    match constraint {
        EngineConstraint::JsonSchema { schema } => Grammar::parse(&json_schema_to_gbnf(schema)?),
        EngineConstraint::Gbnf { grammar } => Grammar::parse(grammar),
    }
}

#[derive(Debug, Clone)]
pub struct GrammarMask {
    matcher: GrammarMatcher,
    vocab: Arc<VocabTable>,
}

impl GrammarMask {
    pub fn new(grammar: Grammar, vocab: Arc<VocabTable>) -> Result<Self, GrammarError> {
        Ok(Self {
            matcher: GrammarMatcher::new(Arc::new(grammar))?,
            vocab,
        })
    }

    pub fn from_constraint(
        constraint: &EngineConstraint,
        vocab: Arc<VocabTable>,
    ) -> Result<Self, GrammarError> {
        Self::new(constraint_grammar(constraint)?, vocab)
    }

    pub fn advance(&mut self, token: u32) -> bool {
        match self.vocab.piece(token) {
            Some(piece) if !piece.is_empty() => self.matcher.advance_str(piece),
            _ => false,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.matcher.is_complete()
    }

    pub fn can_continue(&self) -> bool {
        self.matcher.can_continue()
    }
}

impl TokenMask for GrammarMask {
    fn is_allowed(&self, token_id: u32) -> bool {
        if self.vocab.is_eog(token_id) {
            return self.matcher.is_complete();
        }
        let Some(piece) = self.vocab.piece(token_id) else {
            return false;
        };
        let Some(first) = piece.chars().next() else {
            return false;
        };
        self.matcher.accepts_char(first) && self.matcher.accepts_str(piece)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vocab() -> Arc<VocabTable> {
        let pieces = ["<eos>", "{", "}", "\"a\"", ":", " ", "1", "x", "\"", "a"]
            .iter()
            .map(|p| (*p).to_string())
            .collect();
        let mut eog = vec![false; 10];
        eog[0] = true;
        Arc::new(VocabTable::new(pieces, eog))
    }

    #[test]
    fn mask_allows_only_grammar_continuations_and_eog_when_complete() {
        let schema = EngineConstraint::JsonSchema {
            schema: json!({"type": "object", "properties": {"a": {"type": "integer"}}, "required": ["a"]}),
        };
        let mut mask = GrammarMask::from_constraint(&schema, vocab()).expect("mask");
        assert!(mask.is_allowed(1));
        assert!(!mask.is_allowed(0));
        assert!(!mask.is_allowed(7));
        assert!(mask.advance(1));
        assert!(mask.is_allowed(3));
        assert!(mask.is_allowed(8));
        assert!(!mask.is_allowed(2));
        for token in [3, 4, 5, 6, 2] {
            assert!(mask.is_allowed(token), "token {token}");
            assert!(mask.advance(token));
        }
        assert!(mask.is_complete());
        assert!(mask.is_allowed(0));
        assert!(!mask.advance(7));
    }

    #[test]
    fn gbnf_constraints_and_invalid_grammars() {
        let gbnf = EngineConstraint::Gbnf {
            grammar: "root ::= \"x\"+\n".into(),
        };
        let mask = GrammarMask::from_constraint(&gbnf, vocab()).expect("mask");
        assert!(mask.is_allowed(7));
        assert!(!mask.is_allowed(9));
        let broken = EngineConstraint::Gbnf {
            grammar: "root ::= missing\n".into(),
        };
        assert!(GrammarMask::from_constraint(&broken, vocab()).is_err());
    }
}
