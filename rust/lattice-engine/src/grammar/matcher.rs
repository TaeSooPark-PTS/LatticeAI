use std::collections::HashSet;
use std::sync::Arc;

use super::gbnf::{Element, Grammar, GrammarError};

const MAX_EXPANSION_DEPTH: usize = 512;
const MAX_STACKS: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Pos {
    rule: u32,
    alt: u32,
    idx: u32,
}

type Stack = Vec<Pos>;

#[derive(Debug, Clone)]
pub struct GrammarMatcher {
    grammar: Arc<Grammar>,
    stacks: Vec<Stack>,
}

fn element(grammar: &Grammar, pos: Pos) -> Option<&Element> {
    grammar
        .alternatives(pos.rule as usize)
        .get(pos.alt as usize)
        .and_then(|seq| seq.get(pos.idx as usize))
}

fn push_alternatives(
    grammar: &Grammar,
    base: &Stack,
    rule: usize,
    out: &mut Vec<Stack>,
    seen: &mut HashSet<Stack>,
    depth: usize,
) {
    for alt in 0..grammar.alternatives(rule).len() {
        let mut next = base.clone();
        next.push(Pos {
            rule: rule as u32,
            alt: alt as u32,
            idx: 0,
        });
        expand(grammar, next, out, seen, depth + 1);
    }
}

fn expand(
    grammar: &Grammar,
    mut stack: Stack,
    out: &mut Vec<Stack>,
    seen: &mut HashSet<Stack>,
    depth: usize,
) {
    if depth > MAX_EXPANSION_DEPTH || out.len() >= MAX_STACKS || !seen.insert(stack.clone()) {
        return;
    }
    let Some(&top) = stack.last() else {
        out.push(stack);
        return;
    };
    match element(grammar, top) {
        None => {
            stack.pop();
            expand(grammar, stack, out, seen, depth + 1);
        }
        Some(Element::Chars { .. }) => out.push(stack),
        Some(Element::Rule(rule)) => {
            let rule = *rule;
            stack.pop();
            let next = Pos {
                idx: top.idx + 1,
                ..top
            };
            if element(grammar, next).is_some() {
                stack.push(next);
            }
            push_alternatives(grammar, &stack, rule, out, seen, depth);
        }
    }
}

fn step(grammar: &Grammar, stacks: &[Stack], c: char) -> Vec<Stack> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for stack in stacks {
        let Some(&top) = stack.last() else {
            continue;
        };
        if element(grammar, top).is_some_and(|el| el.matches(c)) {
            let mut next = stack.clone();
            if let Some(last) = next.last_mut() {
                last.idx += 1;
            }
            expand(grammar, next, &mut out, &mut seen, 0);
        }
    }
    out
}

impl GrammarMatcher {
    pub fn new(grammar: Arc<Grammar>) -> Result<Self, GrammarError> {
        let mut stacks = Vec::new();
        let mut seen = HashSet::new();
        push_alternatives(
            &grammar,
            &Vec::new(),
            grammar.root(),
            &mut stacks,
            &mut seen,
            0,
        );
        if stacks.is_empty() {
            return Err(GrammarError("grammar root cannot match anything".into()));
        }
        Ok(Self { grammar, stacks })
    }

    pub fn accepts_char(&self, c: char) -> bool {
        self.stacks.iter().any(|stack| {
            stack
                .last()
                .is_some_and(|&top| element(&self.grammar, top).is_some_and(|el| el.matches(c)))
        })
    }

    pub fn accepts_str(&self, text: &str) -> bool {
        let mut chars = text.chars();
        let Some(first) = chars.next() else {
            return true;
        };
        if !self.accepts_char(first) {
            return false;
        }
        let mut stacks = step(&self.grammar, &self.stacks, first);
        for c in chars {
            if stacks.is_empty() {
                return false;
            }
            stacks = step(&self.grammar, &stacks, c);
        }
        !stacks.is_empty()
    }

    pub fn advance_str(&mut self, text: &str) -> bool {
        let mut stacks = self.stacks.clone();
        for c in text.chars() {
            stacks = step(&self.grammar, &stacks, c);
            if stacks.is_empty() {
                return false;
            }
        }
        self.stacks = stacks;
        true
    }

    pub fn is_complete(&self) -> bool {
        self.stacks.iter().any(Vec::is_empty)
    }

    pub fn can_continue(&self) -> bool {
        self.stacks.iter().any(|stack| !stack.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matcher(src: &str) -> GrammarMatcher {
        GrammarMatcher::new(Arc::new(Grammar::parse(src).expect("parse"))).expect("matcher")
    }

    fn full_match(m: &GrammarMatcher, text: &str) -> bool {
        let mut m = m.clone();
        m.advance_str(text) && m.is_complete()
    }

    #[test]
    fn matches_sequences_alternatives_and_bounded_repetition() {
        let m = matcher("root ::= \"ab\" (\"c\" | \"d\")+ [0-9]{1,2}\n");
        assert!(full_match(&m, "abc1"));
        assert!(full_match(&m, "abdcd42"));
        assert!(!full_match(&m, "ab1"));
        assert!(!full_match(&m, "abc123"));
        assert!(m.accepts_str("abc"));
        assert!(!m.accepts_str("ax"));
    }

    #[test]
    fn rejected_text_leaves_state_untouched_and_completion_is_tracked() {
        let mut m = matcher("root ::= \"yes\" | \"no\"\n");
        assert!(!m.is_complete());
        assert!(!m.advance_str("maybe"));
        assert!(m.advance_str("ye"));
        assert!(!m.is_complete());
        assert!(m.advance_str("s"));
        assert!(m.is_complete());
        assert!(!m.can_continue());
    }

    #[test]
    fn nullable_loops_and_left_recursion_terminate() {
        let nullable = matcher("root ::= item* \"!\"\nitem ::= \"a\" | \n");
        assert!(full_match(&nullable, "aaa!"));
        assert!(full_match(&nullable, "!"));
        let left = matcher("root ::= root \"x\" | \"y\"\n");
        assert!(full_match(&left, "y"));
    }

    #[test]
    fn any_char_dot_accepts_unicode() {
        let m = matcher("root ::= . .\n");
        assert!(full_match(&m, "\u{e9}\u{1F600}"));
        assert!(!full_match(&m, "a"));
    }
}
