//! Transcripts with times, and the units an edit moves around.

use lattice_pack_sdk::{PackError, PackResult};
use serde::{Deserialize, Serialize};

/// Times may pass the end of the recording by this much. Recognizers round.
const END_TOLERANCE_MS: u64 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Word {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// One sentence or phrase, as speech recognition returns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// Without words, the segment can only be kept or dropped as a whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
}

/// The smallest piece of speech that an edit can move: a word, or a segment without words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub segment: usize,
    /// First sample frame.
    pub start: u64,
    /// Sample frame after the last one.
    pub end: u64,
    pub text: String,
    pub is_word: bool,
}

/// Turns milliseconds into sample frames.
pub fn frame_at(ms: u64, rate: u32) -> u64 {
    (ms * u64::from(rate) + 500) / 1_000
}

/// Turns sample frames into milliseconds.
pub fn ms_at(frame: u64, rate: u32) -> u64 {
    (frame * 1_000 + u64::from(rate) / 2) / u64::from(rate)
}

/// Checks a transcript against its recording and lists its units in order.
pub fn units(segments: &[Segment], rate: u32, frames: u64) -> PackResult<Vec<Unit>> {
    let mut units: Vec<Unit> = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        let whole = [Word {
            start_ms: segment.start_ms,
            end_ms: segment.end_ms,
            text: segment.text.clone(),
        }];
        let is_word = !segment.words.is_empty();
        let pieces: &[Word] = if is_word { &segment.words } else { &whole };
        for (number, piece) in pieces.iter().enumerate() {
            let field = if is_word {
                format!("/transcript/{index}/words/{number}")
            } else {
                format!("/transcript/{index}")
            };
            let problem = |message: &str| Err(PackError::invalid(message).at(field.clone()));
            if piece.end_ms < piece.start_ms {
                return problem("ends before it starts");
            }
            if piece.end_ms > ms_at(frames, rate) + END_TOLERANCE_MS {
                return problem("lies after the end of the recording");
            }
            let start = frame_at(piece.start_ms, rate).min(frames);
            let end = frame_at(piece.end_ms, rate).min(frames);
            let start = match units.last() {
                // WHY: recognizers let neighbouring words overlap a little; an edit needs one border.
                Some(last) if start < last.end && end >= last.end => last.end,
                Some(last) if start < last.end => return problem("is out of order"),
                _ => start,
            };
            units.push(Unit {
                segment: index,
                start,
                end,
                text: piece.text.clone(),
                is_word,
            });
        }
    }
    if units.is_empty() {
        return Err(PackError::invalid("the transcript is empty").at("/transcript"));
    }
    Ok(units)
}

/// Units with their new times, in the order they are heard, as a transcript.
///
/// `placed` holds the number of the unit, its start and its end in milliseconds.
pub fn rebuild(units: &[Unit], placed: &[(usize, u64, u64)]) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    let mut last: Option<usize> = None;
    for &(number, start_ms, end_ms) in placed {
        let unit = &units[number];
        let follows = last.is_some_and(|last| {
            last < number && units[last].segment == unit.segment && unit.is_word
        });
        last = Some(number);
        let word = Word {
            start_ms,
            end_ms,
            text: unit.text.clone(),
        };
        match segments.last_mut() {
            Some(segment) if follows => {
                segment.end_ms = end_ms;
                segment.words.push(word);
            }
            _ => segments.push(Segment {
                start_ms,
                end_ms,
                text: unit.text.clone(),
                words: if unit.is_word { vec![word] } else { Vec::new() },
            }),
        }
    }
    for segment in &mut segments {
        if !segment.words.is_empty() {
            segment.text = join(&segment.words);
        }
    }
    segments
}

/// Words as running text. Recognizers either keep the space inside the word or leave it out.
fn join(words: &[Word]) -> String {
    let spaced = words
        .iter()
        .any(|word| word.text.starts_with(char::is_whitespace));
    let parts: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    let text = parts.join(if spaced { "" } else { " " });
    text.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(start_ms: u64, end_ms: u64, text: &str) -> Word {
        Word {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    fn segment(words: Vec<Word>) -> Segment {
        Segment {
            start_ms: 0,
            end_ms: 0,
            text: String::new(),
            words,
        }
    }

    #[test]
    fn overlapping_words_get_one_border_and_disorder_is_refused() -> PackResult<()> {
        let good = [segment(vec![word(0, 520, "a"), word(480, 900, "b")])];
        let units = units(&good, 1_000, 1_000)?;
        assert_eq!((units[0].end, units[1].start), (520, 520));
        for (words, field) in [
            (
                vec![word(500, 900, "a"), word(100, 400, "b")],
                "/transcript/0/words/1",
            ),
            (vec![word(500, 400, "a")], "/transcript/0/words/0"),
            (vec![word(500, 2_100, "a")], "/transcript/0/words/0"),
            (vec![], "/transcript"),
        ] {
            let segments = if words.is_empty() {
                Vec::new()
            } else {
                vec![segment(words)]
            };
            let error = super::units(&segments, 1_000, 1_000).err();
            assert_eq!(error.and_then(|error| error.field).as_deref(), Some(field));
        }
        Ok(())
    }

    #[test]
    fn text_keeps_the_spacing_of_the_recognizer() {
        assert_eq!(
            join(&[word(0, 1, " Hello"), word(1, 2, ","), word(2, 3, " you")]),
            "Hello, you"
        );
        assert_eq!(
            join(&[word(0, 1, "안녕"), word(1, 2, "여러분")]),
            "안녕 여러분"
        );
    }
}
