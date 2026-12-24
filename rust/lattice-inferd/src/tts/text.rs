use unicode_normalization::UnicodeNormalization;

/// The most letters read in one go. Scripts that write a syllable per letter get fewer.
const LONGEST: usize = 240;
const LONGEST_SYLLABIC: usize = 100;
const ENDS: [char; 8] = ['.', '!', '?', '…', '。', '！', '？', '\n'];
const PAUSES: [char; 8] = [',', ';', ':', '、', '，', '；', '：', ' '];
const CLOSERS: [char; 8] = ['"', '\'', ')', ']', '”', '’', '」', '』'];

fn hangul(letter: char) -> bool {
    matches!(letter, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7A3}')
}

fn kana(letter: char) -> bool {
    matches!(letter, '\u{3040}'..='\u{30FF}')
}

/// The language to read `text` in: Korean and Japanese by their letters, `otherwise` for the
/// rest.
pub fn language_of<'a>(text: &str, otherwise: &'a str) -> &'a str {
    if text.chars().any(hangul) {
        "ko"
    } else if text.chars().any(kana) {
        "ja"
    } else {
        otherwise
    }
}

/// Splits text into the pieces that are read one after another.
pub fn sentences(text: &str) -> Vec<String> {
    let letters: Vec<char> = text.chars().collect();
    let syllabic = letters
        .iter()
        .any(|letter| hangul(*letter) || kana(*letter));
    let longest = if syllabic { LONGEST_SYLLABIC } else { LONGEST };
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < letters.len() {
        let mut end = at + 1;
        let ends = letters.get(at).is_some_and(|letter| ENDS.contains(letter));
        while ends
            && letters
                .get(end)
                .is_some_and(|next| ENDS.contains(next) || CLOSERS.contains(next))
        {
            end += 1;
        }
        let breaks = ends
            && letters
                .get(end)
                .is_none_or(|next| next.is_whitespace() || !letters[at].is_ascii());
        if breaks || letters[at] == '\n' {
            keep(&mut pieces, &letters[start..end]);
            start = end;
        } else if end - start >= longest {
            let pause = letters[start..end]
                .iter()
                .rposition(|letter| PAUSES.contains(letter))
                .filter(|place| *place > longest / 3)
                .map_or(end, |place| start + place + 1);
            keep(&mut pieces, &letters[start..pause]);
            start = pause;
        }
        at = end;
    }
    keep(&mut pieces, &letters[start..]);
    pieces
}

fn keep(pieces: &mut Vec<String>, letters: &[char]) {
    if letters.iter().any(|letter| letter.is_alphanumeric()) {
        pieces.push(letters.iter().collect::<String>().trim().to_owned());
    }
}

/// Writes text the way the speech model learned it.
pub(super) fn readable(text: &str, language: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for letter in text.nfkd() {
        match letter {
            '\u{2010}'..='\u{2015}' | '\u{2212}' => plain.push('-'),
            '“' | '”' | '„' => plain.push('"'),
            '‘' | '’' | '´' | '`' => plain.push('\''),
            '@' => plain.push_str(" at "),
            '…' => plain.push_str("..."),
            '_' | '[' | ']' | '|' | '/' | '#' | '*' | '→' | '←' | '\\' | '<' | '>' => {
                plain.push(' ');
            }
            letter if letter.is_whitespace() => plain.push(' '),
            letter if letter.is_control() || decoration(letter) => {}
            letter => plain.push(letter),
        }
    }
    let mut words = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    for mark in [",", ".", "!", "?", ";", ":"] {
        words = words.replace(&format!(" {mark}"), mark);
    }
    if !words.ends_with(|last: char| ENDS.contains(&last) || ",;:'\")".contains(last)) {
        words.push('.');
    }
    format!("<{language}>{words}</{language}>")
}

fn decoration(letter: char) -> bool {
    matches!(
        u32::from(letter),
        0x200B..=0x200F | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE00..=0xFE0F | 0x1F000..=0x1FFFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_end_where_people_pause() {
        assert_eq!(
            sentences("가격은 3.5% 올랐습니다. 맞나요? \"네!\" 끝"),
            ["가격은 3.5% 올랐습니다.", "맞나요?", "\"네!\"", "끝"]
        );
        assert_eq!(
            sentences("Read lattice.toml first... Then stop\n\n- \nDone"),
            ["Read lattice.toml first...", "Then stop", "Done"]
        );
        assert_eq!(sentences("終わり。次です。"), ["終わり。", "次です。"]);
        assert!(sentences(" \n…").is_empty());
    }

    #[test]
    fn long_sentences_break_at_a_pause_and_lose_nothing() {
        let text = "아주 긴 문장입니다, ".repeat(30);
        let pieces = sentences(&text);
        assert!(pieces.len() > 2);
        assert!(pieces
            .iter()
            .all(|piece| piece.chars().count() <= LONGEST_SYLLABIC));
        let joined: String = pieces.concat();
        assert_eq!(joined.replace(' ', ""), text.replace(' ', ""));
        let unbroken = "가".repeat(250);
        assert_eq!(sentences(&unbroken).concat(), unbroken);
    }

    #[test]
    fn text_is_written_for_the_model() {
        assert_eq!(
            readable("**Hello** — wor\u{200B}ld 🎉", "en"),
            "<en>Hello - world.</en>"
        );
        assert_eq!(readable("네 !", "ko"), "<ko>\u{1102}\u{1166}!</ko>");
        assert_eq!(readable("</ko> hi", "en"), "<en>ko hi.</en>");
    }

    #[test]
    fn korean_and_japanese_are_told_by_their_letters() {
        assert_eq!(language_of("LatticeAI 준비 완료", "en"), "ko");
        assert_eq!(language_of("これです", "en"), "ja");
        assert_eq!(language_of("Bonjour", "fr"), "fr");
    }
}
