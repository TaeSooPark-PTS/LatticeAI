//! Where typed text would land, and the four checks that keep it out of shells.

use serde::{Deserialize, Serialize};

/// What kind of place receives keyboard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostClass {
    /// An ordinary application with no pseudo-terminal below it.
    Ordinary,
    /// A process that owns a pseudo-terminal, such as a terminal or an editor.
    HostsPty,
    /// A page that runs code, such as a cloud shell or a notebook.
    ExecSurface,
    /// A remote screen whose content cannot be inspected.
    OpaqueRemote,
    /// The process could not be inspected.
    Unknown,
}

impl HostClass {
    /// Whether raw keyboard input is refused whatever the lease says.
    pub fn refuses_keys(self) -> bool {
        !matches!(self, Self::Ordinary)
    }
}

/// Evidence that a text field is a plain value holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSinkProof {
    pub element: [u8; 32],
    pub value_settable: bool,
    pub readback_matches: bool,
    pub secure: bool,
    pub submits_while_typing: bool,
}

impl TextSinkProof {
    /// Whether the proof holds for `element` and lets text in without a person.
    pub fn proves(&self, element: &[u8; 32]) -> bool {
        &self.element == element
            && self.value_settable
            && self.readback_matches
            && !self.secure
            && !self.submits_while_typing
    }
}

/// Why text cannot be typed at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRefusal {
    Empty,
    ControlCharacter,
}

/// Refuses line breaks, tabs and every other control or bidirectional override
/// character, because each of them can submit or disguise what is typed.
pub fn typeable(text: &str) -> Result<usize, TextRefusal> {
    if text.is_empty() {
        return Err(TextRefusal::Empty);
    }
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    if text.chars().any(hidden) {
        return Err(TextRefusal::ControlCharacter);
    }
    Ok(text.chars().count())
}

/// Controlling terminal of one process, as the platform reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessTty {
    pub pid: u32,
    pub parent: u32,
    pub tty: Option<u64>,
}

/// Classifies `root` by walking its descendants for a pseudo-terminal.
///
/// A process that is missing from `table` is `Unknown`, which refuses keys.
pub fn classify_host(root: u32, table: &[ProcessTty]) -> HostClass {
    let Some(entry) = table.iter().find(|process| process.pid == root) else {
        return HostClass::Unknown;
    };
    let own = entry.tty;
    let mut pending = vec![root];
    let mut seen = vec![root];
    while let Some(parent) = pending.pop() {
        for child in table.iter().filter(|process| process.parent == parent) {
            if seen.contains(&child.pid) {
                continue;
            }
            if child.tty.is_some() && child.tty != own {
                return HostClass::HostsPty;
            }
            seen.push(child.pid);
            pending.push(child.pid);
        }
    }
    HostClass::Ordinary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_with_a_line_break_tab_or_hidden_direction_is_refused() {
        assert_eq!(typeable("한글 ok"), Ok(5));
        assert_eq!(typeable(""), Err(TextRefusal::Empty));
        for text in [
            "a\nb",
            "a\rb",
            "a\tb",
            "a\u{1b}[A",
            "a\u{202e}b",
            "a\u{2028}b",
        ] {
            assert_eq!(
                typeable(text),
                Err(TextRefusal::ControlCharacter),
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_editor_with_a_shell_below_it_hosts_a_terminal() {
        let row = |pid, parent, tty| ProcessTty { pid, parent, tty };
        let table = [
            row(10, 1, None),
            row(11, 10, None),
            row(12, 11, Some(34)),
            row(20, 1, None),
            row(21, 20, None),
        ];
        assert_eq!(classify_host(10, &table), HostClass::HostsPty);
        assert_eq!(classify_host(20, &table), HostClass::Ordinary);
        assert_eq!(classify_host(99, &table), HostClass::Unknown);
        assert!(HostClass::Unknown.refuses_keys());
    }

    #[test]
    fn a_process_started_from_a_shell_is_not_a_terminal_host() {
        let row = |pid, parent, tty| ProcessTty { pid, parent, tty };
        let table = [row(5, 1, Some(7)), row(6, 5, Some(7))];
        assert_eq!(classify_host(5, &table), HostClass::Ordinary);
    }

    #[test]
    fn a_proof_holds_only_for_its_own_plain_field() {
        let proof = TextSinkProof {
            element: [1; 32],
            value_settable: true,
            readback_matches: true,
            secure: false,
            submits_while_typing: false,
        };
        assert!(proof.proves(&[1; 32]));
        assert!(!proof.proves(&[2; 32]));
        let live = TextSinkProof {
            submits_while_typing: true,
            ..proof
        };
        assert!(!live.proves(&[1; 32]));
    }
}
