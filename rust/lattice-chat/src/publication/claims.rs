use super::PublicationMode;

const MAX_CLAIM_BYTES: usize = 2048;

/// Holds generated text back until a unit of it can be checked and published.
///
/// Released pieces always concatenate to the text that was pushed.
#[derive(Debug)]
pub struct ClaimBuffer {
    mode: PublicationMode,
    pending: String,
}

impl ClaimBuffer {
    pub fn new(mode: PublicationMode) -> Self {
        Self {
            mode,
            pending: String::new(),
        }
    }

    /// Adds text and returns the units that are now complete.
    pub fn push(&mut self, text: &str) -> Vec<String> {
        match self.mode {
            PublicationMode::NoPublication => return Vec::new(),
            PublicationMode::TokenStreaming => {
                return if text.is_empty() {
                    Vec::new()
                } else {
                    vec![text.to_string()]
                }
            }
            PublicationMode::ClaimBuffered | PublicationMode::FullBuffered => {
                self.pending.push_str(text);
            }
        }
        let mut claims = Vec::new();
        if self.mode == PublicationMode::ClaimBuffered {
            while let Some(end) = claim_end(&self.pending) {
                let rest = self.pending.split_off(end);
                claims.push(std::mem::replace(&mut self.pending, rest));
            }
        }
        claims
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

fn claim_end(text: &str) -> Option<usize> {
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
            }
            '。' | '！' | '？' => return Some(end),
            '.' | '!' | '?' => {
                let marker = text[line_start..index].trim();
                let numbered = !marker.is_empty() && marker.chars().all(|c| c.is_ascii_digit());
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
