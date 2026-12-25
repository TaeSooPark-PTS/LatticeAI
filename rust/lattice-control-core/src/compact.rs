//! Choosing one element with a handful of characters, and looking a few steps
//! ahead without touching anything.
//!
//! When the accessibility tree has exactly one element for a step, no model is
//! asked. Otherwise the reply is `op,index`, held to that form by a grammar
//! that only knows the candidates.

use std::collections::VecDeque;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::outline::{ScreenOutline, SeenElement};
use crate::semantic::{fold_label, MacroStep, Resolution};

/// Most characters of a reply: one for the operation, a comma and an index of
/// at most three digits. A reply of so few bytes is at most as many tokens,
/// and one more ends it.
pub const REPLY_CHARS: usize = 5;
/// Most tokens a reply may take.
pub const REPLY_TOKENS: u32 = 8;
/// Most candidates one question offers.
pub const MAX_CANDIDATES: usize = 40;

/// Steps that are prepared while another one runs.
pub const MAX_AHEAD: usize = 3;
/// How long something prepared may be used.
pub const AHEAD_TTL_MS: u64 = 2_000;
/// Most memory the prepared steps may take.
pub const MAX_AHEAD_BYTES: usize = 16 * 1024 * 1024;

/// What to do with the chosen element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    None = 0,
    Press = 1,
    Write = 2,
    Scroll = 3,
    Point = 4,
}

impl Op {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Press,
        Self::Write,
        Self::Scroll,
        Self::Point,
    ];

    pub fn code(self) -> u8 {
        self as u8
    }
}

/// A reply that names one of the candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub op: Op,
    pub index: u32,
}

/// The elements a phrase may mean: those it names exactly, or else those whose
/// label contains it. Elements that do something come before plain text.
pub fn candidates<'a>(outline: &'a ScreenOutline, phrase: &str) -> Vec<&'a SeenElement> {
    let wanted = fold_label(phrase);
    if wanted.is_empty() {
        return Vec::new();
    }
    let usable = || outline.elements.iter().filter(|element| element.enabled);
    if let Some(named) = usable().find(|element| element.id == phrase.trim()) {
        return vec![named];
    }
    let with = |fits: &dyn Fn(&str) -> bool| {
        let all: Vec<&SeenElement> = usable()
            .filter(|element| fits(&fold_label(&element.label)))
            .collect();
        let acting: Vec<&SeenElement> = all
            .iter()
            .copied()
            .filter(|element| element.can_be_pressed() || element.takes_text())
            .collect();
        if acting.is_empty() {
            all
        } else {
            acting
        }
    };
    let exact = with(&|label| label == wanted);
    if !exact.is_empty() {
        return exact;
    }
    with(&|label| label.contains(&wanted))
}

/// The grammar of a reply about `among`, or nothing if there is no choice.
pub fn grammar(ops: &[Op], among: &[&SeenElement]) -> Option<String> {
    if ops.is_empty() || among.is_empty() || among.len() > MAX_CANDIDATES {
        return None;
    }
    let any_of = |parts: Vec<String>| parts.join(" | ");
    let ops = any_of(ops.iter().map(|op| format!("\"{}\"", op.code())).collect());
    let indices = any_of(
        among
            .iter()
            .map(|element| format!("\"{}\"", element.index))
            .collect(),
    );
    Some(format!(
        "root ::= op \",\" index\nop ::= {ops}\nindex ::= {indices}\n"
    ))
}

/// Reads a reply. Anything but an offered operation and element is no choice.
pub fn read(reply: &str, ops: &[Op], among: &[&SeenElement]) -> Option<Choice> {
    let reply = reply.trim();
    if reply.len() > REPLY_CHARS {
        return None;
    }
    let (op, index) = reply.split_once(',')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(op) || !digits(index) {
        return None;
    }
    let code: u8 = op.parse().ok()?;
    let index: u32 = index.parse().ok()?;
    let op = ops.iter().copied().find(|op| op.code() == code)?;
    among
        .iter()
        .any(|element| element.index == index)
        .then_some(Choice { op, index })
}

/// The candidates as lines of a question. Labels come from the screen, so they
/// are written as quoted data.
pub fn menu(among: &[&SeenElement]) -> String {
    let mut lines = String::new();
    for element in among {
        let within = element
            .within
            .as_ref()
            .map_or(String::new(), |part| format!(" in {:?}", part.label));
        if writeln!(
            lines,
            "{} {} {:?}{within} at {:.0},{:.0}",
            element.index,
            element.role.trim_start_matches("AX"),
            element.label,
            element.frame.x,
            element.frame.y
        )
        .is_err()
        {
            break;
        }
    }
    lines
}

struct Prepared {
    step: usize,
    element: SeenElement,
    at_ms: u64,
}

fn size_of(element: &SeenElement) -> usize {
    std::mem::size_of::<Prepared>()
        + element.id.len()
        + element.role.len()
        + element.label.len()
        + element.digest.len()
        + element.actions.iter().map(String::len).sum::<usize>()
        + element
            .within
            .as_ref()
            .map_or(0, |part| part.role.len() + part.label.len())
}

/// Targets of the next steps, found in a window that was already read.
///
/// It only remembers what was seen. The control process still finds the
/// element again and refuses the step if it is no longer the same one.
#[derive(Default)]
pub struct Lookahead {
    prepared: VecDeque<Prepared>,
    bytes: usize,
}

impl Lookahead {
    /// Finds the targets of the steps after `done` in `outline`. It stops at
    /// the first step whose target is not there yet or is not the only one.
    pub fn prepare(
        &mut self,
        steps: &[MacroStep],
        done: usize,
        outline: &ScreenOutline,
        now_ms: u64,
    ) {
        self.discard();
        let next = steps.iter().enumerate().skip(done + 1).take(MAX_AHEAD);
        for (step, wanted) in next {
            let Resolution::One(element) = wanted.target.resolve(outline) else {
                break;
            };
            let bytes = size_of(element);
            if !element.enabled || self.bytes + bytes > MAX_AHEAD_BYTES {
                break;
            }
            self.bytes += bytes;
            self.prepared.push_back(Prepared {
                step,
                element: element.clone(),
                at_ms: now_ms,
            });
        }
    }

    /// The target of `step`, if it was prepared and is still fresh.
    pub fn take(&mut self, step: usize, now_ms: u64) -> Option<SeenElement> {
        while let Some(first) = self.prepared.pop_front() {
            self.bytes = self.bytes.saturating_sub(size_of(&first.element));
            if first.step == step {
                let fresh = now_ms.saturating_sub(first.at_ms) <= AHEAD_TTL_MS;
                return fresh.then_some(first.element);
            }
        }
        None
    }

    /// Forgets everything, which a failed step has to do at once.
    pub fn discard(&mut self) {
        self.prepared.clear();
        self.bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.prepared.len()
    }

    pub fn is_empty(&self) -> bool {
        self.prepared.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline::tests::{element, outline};
    use crate::semantic::{MacroAct, MacroCheck, SemanticTarget};

    fn screen() -> ScreenOutline {
        outline(vec![
            element("a", "AXButton", "Send", 0.0, 0.0),
            element("b", "AXButton", "Send later", 0.0, 30.0),
            element("c", "AXButton", "Send later", 0.0, 60.0),
            element("d", "AXTextField", "To", 0.0, 90.0),
        ])
    }

    #[test]
    fn one_exact_name_needs_no_model() {
        let seen = screen();
        let ids = |phrase: &str| -> Vec<String> {
            candidates(&seen, phrase)
                .iter()
                .map(|e| e.id.clone())
                .collect()
        };
        assert_eq!(ids("send"), ["a"]);
        assert_eq!(ids("later"), ["b", "c"]);
        assert_eq!(ids("d"), ["d"]);
        assert!(ids("").is_empty());
        assert!(ids("nothing").is_empty());
    }

    #[test]
    fn plain_text_and_disabled_elements_are_the_last_resort() {
        let mut off = element("off", "AXButton", "Save", 0.0, 0.0);
        off.enabled = false;
        let mut text = element("text", "AXStaticText", "Save", 0.0, 30.0);
        text.actions.clear();
        let seen = outline(vec![
            off.clone(),
            text.clone(),
            element("on", "AXButton", "Save", 0.0, 60.0),
        ]);
        assert_eq!(candidates(&seen, "save")[0].id, "on");
        let seen = outline(vec![off, text]);
        assert_eq!(candidates(&seen, "save")[0].id, "text");
    }

    #[test]
    fn the_grammar_knows_only_what_was_offered() {
        let seen = screen();
        let among = candidates(&seen, "later");
        let written = grammar(&[Op::None, Op::Press], &among).expect("grammar");
        assert_eq!(
            written,
            "root ::= op \",\" index\nop ::= \"0\" | \"1\"\nindex ::= \"1\" | \"2\"\n"
        );
        assert!(grammar(&[], &among).is_none());
        assert!(grammar(&[Op::Press], &[]).is_none());
        let menu = menu(&among);
        assert_eq!(
            menu,
            "1 Button \"Send later\" at 0,30\n2 Button \"Send later\" at 0,60\n"
        );
    }

    #[test]
    fn a_reply_is_short_and_exact() {
        let seen = screen();
        let among = candidates(&seen, "later");
        let ops = [Op::Press];
        let choice = read(" 1,2\n", &ops, &among).expect("choice");
        assert_eq!((choice.op, choice.index), (Op::Press, 2));
        for bad in [
            "1,3",
            "2,1",
            "1",
            "1,",
            ",1",
            "1, 2",
            "+1,2",
            "1,2 and more",
            "{}",
        ] {
            assert_eq!(read(bad, &ops, &among), None, "{bad}");
        }
        let longest = format!("{},{}", Op::Point.code(), crate::outline::MAX_ELEMENTS - 1);
        assert_eq!(longest.len(), REPLY_CHARS);
        assert!(REPLY_CHARS < REPLY_TOKENS as usize);
    }

    fn step(role: &str, label: &str) -> MacroStep {
        MacroStep {
            target: SemanticTarget {
                app: "com.example.notes".into(),
                role: role.into(),
                label: label.into(),
                within: None,
            },
            act: MacroAct::Press,
            after: MacroCheck::Changed,
        }
    }

    #[test]
    fn three_steps_are_prepared_and_grow_old() {
        let seen = outline(
            (0..6)
                .map(|n| element(&format!("e{n}"), "AXButton", &format!("B{n}"), 0.0, 0.0))
                .collect(),
        );
        let steps: Vec<MacroStep> = (0..6).map(|n| step("AXButton", &format!("B{n}"))).collect();
        let mut ahead = Lookahead::default();
        ahead.prepare(&steps, 0, &seen, 100);
        assert_eq!(ahead.len(), MAX_AHEAD);
        assert!(ahead.bytes() > 0 && ahead.bytes() < MAX_AHEAD_BYTES);
        assert_eq!(ahead.take(1, 150).map(|e| e.id), Some("e1".into()));
        assert_eq!(ahead.take(3, 150).map(|e| e.id), Some("e3".into()));
        assert!(ahead.is_empty());
        assert_eq!(ahead.bytes(), 0);
        ahead.prepare(&steps, 0, &seen, 100);
        assert_eq!(ahead.take(1, 100 + AHEAD_TTL_MS + 1), None);
        ahead.prepare(&steps, 0, &seen, 100);
        ahead.discard();
        assert_eq!(ahead.take(1, 100), None);
    }

    #[test]
    fn what_is_not_there_yet_is_not_guessed() {
        let seen = screen();
        let steps = [
            step("AXButton", "Send"),
            step("AXTextField", "To"),
            step("AXButton", "Send later"),
            step("AXTextField", "To"),
        ];
        let mut ahead = Lookahead::default();
        ahead.prepare(&steps, 0, &seen, 0);
        assert_eq!(ahead.len(), 1);
    }
}
