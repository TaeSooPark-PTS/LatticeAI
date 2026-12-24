use super::PublicationMode;

const MAX_CLAIM_BYTES: usize = 2048;

/// Holds generated text back until a unit of it can be checked and published.
///
/// Released pieces always concatenate to the text that was pushed.
#[derive(Debug)]
pub struct ClaimBuffer {
    mode: PublicationMode,
    pending: String,
    line_start: bool,
}

impl ClaimBuffer {
    pub fn new(mode: PublicationMode) -> Self {
        Self {
            mode,
            pending: String::new(),
            line_start: true,
        }
    }

    /// Adds text and returns the units that are now complete.
    pub fn push(&mut self, text: &str) -> Vec<String> {
        match self.mode {
            PublicationMode::NoPublication => return Vec::new(),
            PublicationMode::TokenStreaming => {
                self.pending.push_str(text);
                return self.stream();
            }
            PublicationMode::ClaimBuffered | PublicationMode::FullBuffered => {
                self.pending.push_str(text);
            }
        }
        let mut claims = Vec::new();
        if self.mode == PublicationMode::ClaimBuffered {
            while let Some(end) = claim_end(&self.pending, true) {
                let rest = self.pending.split_off(end);
                claims.push(std::mem::replace(&mut self.pending, rest));
            }
        }
        claims
    }

    /// Releases text at once, but holds a sentence from its first digit on until it is complete.
    fn stream(&mut self) -> Vec<String> {
        let mut pieces = Vec::new();
        while let Some(digit) = self.pending.find(|ch: char| ch.is_ascii_digit()) {
            if digit > 0 {
                self.release(digit, &mut pieces);
            }
            let line_start = self.line_start;
            let Some(end) = claim_end(&self.pending, line_start) else {
                return pieces;
            };
            self.release(end, &mut pieces);
        }
        if !self.pending.is_empty() {
            self.release(self.pending.len(), &mut pieces);
        }
        pieces
    }

    fn release(&mut self, end: usize, pieces: &mut Vec<String>) {
        let rest = self.pending.split_off(end);
        let piece = std::mem::replace(&mut self.pending, rest);
        for ch in piece.chars() {
            self.line_start = ch == '\n' || (self.line_start && ch.is_whitespace());
        }
        pieces.push(piece);
    }

    /// Returns whatever is left once the model has stopped.
    pub fn finish(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.pending);
        (!rest.is_empty()).then_some(rest)
    }

    /// Forgets text that must not be published.
    pub fn discard(&mut self) {
        self.pending.clear();
    }
}

/// `at_line_start` tells whether a number at the start of `text` can be a list marker.
fn claim_end(text: &str, at_line_start: bool) -> Option<usize> {
    let mut list_marker = at_line_start;
    let mut line_start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, current)) = chars.next() {
        let end = index + current.len_utf8();
        match current {
            '\n' => {
                if !text[line_start..index].trim().is_empty() {
                    return Some(end);
                }
                line_start = end;
                list_marker = true;
            }
            '。' | '！' | '？' => return Some(end),
            '.' | '!' | '?' => {
                let marker = text[line_start..index].trim();
                let numbered =
                    list_marker && !marker.is_empty() && marker.chars().all(|c| c.is_ascii_digit());
                let ends = chars.peek().is_some_and(|(_, next)| next.is_whitespace());
                if ends && !numbered {
                    return Some(end);
                }
            }
            _ => {}
        }
    }
    if text.len() < MAX_CLAIM_BYTES {
        return None;
    }
    text.rfind(char::is_whitespace)
        .filter(|index| *index > 0)
        .or(Some(text.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mode: PublicationMode, text: &str) -> Vec<String> {
        let mut buffer = ClaimBuffer::new(mode);
        let mut out = Vec::new();
        for piece in text.chars() {
            out.extend(buffer.push(&piece.to_string()));
        }
        out.extend(buffer.finish());
        assert_eq!(buffer.finish(), None);
        out
    }

    #[test]
    fn sentences_are_released_whole_and_nothing_is_lost() {
        let text = "Pi is 3.14 today. 회의는 5월입니다. 다음!\n\n1. First item\n2. 日本語。次";
        let claims = run(PublicationMode::ClaimBuffered, text);
        assert_eq!(
            claims,
            [
                "Pi is 3.14 today.",
                " 회의는 5월입니다.",
                " 다음!",
                "\n\n1. First item\n",
                "2. 日本語。",
                "次"
            ]
        );
        assert_eq!(claims.concat(), text);
    }

    #[test]
    fn a_sentence_waits_for_the_character_after_its_full_stop() {
        let mut buffer = ClaimBuffer::new(PublicationMode::ClaimBuffered);
        assert!(buffer.push("It costs 3.").is_empty());
        assert!(buffer.push("50 now").is_empty());
        assert_eq!(buffer.push(". Then"), ["It costs 3.50 now."]);
        buffer.discard();
        assert_eq!(buffer.finish(), None);
    }

    #[test]
    fn streamed_text_waits_only_while_a_sentence_holds_numbers() {
        let mut buffer = ClaimBuffer::new(PublicationMode::TokenStreaming);
        assert_eq!(buffer.push("The su"), ["The su"]);
        assert_eq!(buffer.push("m is 2 "), ["m is "]);
        assert!(buffer.push("+ 2 = 5").is_empty());
        assert_eq!(buffer.push(". And"), ["2 + 2 = 5.", " And"]);
        assert_eq!(buffer.push(" in 2024. Then"), [" in ", "2024.", " Then"]);
        assert_eq!(buffer.push("\n1. one"), ["\n"]);
        assert_eq!(buffer.finish().as_deref(), Some("1. one"));
    }

    #[test]
    fn text_without_sentences_is_still_bounded() {
        for text in ["가".repeat(4000), "word ".repeat(2000)] {
            let claims = run(PublicationMode::ClaimBuffered, &text);
            assert!(claims.len() > 1);
            assert!(claims
                .iter()
                .all(|claim| claim.len() <= MAX_CLAIM_BYTES + 4));
            assert_eq!(claims.concat(), text);
        }
    }

    #[test]
    fn the_other_modes_release_everything_at_once_at_the_end_or_never() {
        let text = "One. Two. ";
        assert_eq!(run(PublicationMode::TokenStreaming, text).len(), 10);
        assert_eq!(run(PublicationMode::FullBuffered, text), [text]);
        assert!(run(PublicationMode::NoPublication, text).is_empty());
    }
}
