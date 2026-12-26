//! Korean braille with its abbreviations.

use crate::cell::Braille;
use crate::latin;

const FIRST: [&str; 19] = [
    "4", "6 4", "14", "24", "6 24", "5", "15", "45", "6 45", "6", "6 6", "", "46", "6 46", "56",
    "124", "125", "145", "245",
];
const MIDDLE: [&str; 21] = [
    "126",
    "1235",
    "345",
    "345 1235",
    "234",
    "1345",
    "156",
    "34",
    "136",
    "1236",
    "1236 1235",
    "13456",
    "346",
    "134",
    "1234",
    "1234 1235",
    "134 1235",
    "146",
    "246",
    "2456",
    "135",
];
/// Final consonants, each as its parts.
const LAST: [&[&str]; 28] = [
    &[],
    &["1"],
    &["1", "1"],
    &["1", "3"],
    &["25"],
    &["25", "13"],
    &["25", "356"],
    &["35"],
    &["2"],
    &["2", "1"],
    &["2", "26"],
    &["2", "12"],
    &["2", "3"],
    &["2", "236"],
    &["2", "256"],
    &["2", "356"],
    &["26"],
    &["12"],
    &["12", "3"],
    &["3"],
    &["34"],
    &["2356"],
    &["13"],
    &["23"],
    &["235"],
    &["236"],
    &["256"],
    &["356"],
];
/// A vowel with the first part of a final consonant.
const JOINED: [(usize, &str, &str); 14] = [
    (4, "1", "1456"),
    (4, "25", "23456"),
    (4, "2", "2345"),
    (6, "25", "16"),
    (6, "2", "1256"),
    (6, "2356", "12456"),
    (8, "1", "1346"),
    (8, "25", "12356"),
    (8, "2356", "123456"),
    (13, "25", "1245"),
    (13, "2", "12346"),
    (18, "25", "1356"),
    (18, "2", "2346"),
    (20, "25", "12345"),
];
const WORDS: [(&str, &str); 7] = [
    ("그리하여", "1 156"),
    ("그러므로", "1 26"),
    ("그래서", "1 234"),
    ("그러나", "1 14"),
    ("그러면", "1 25"),
    ("그런데", "1 1345"),
    ("그리고", "1 136"),
];
const SIGNS: [(char, &str); 32] = [
    ('.', "256"),
    (',', "5"),
    ('?', "236"),
    ('!', "235"),
    ('·', "5 23"),
    (':', "5 2"),
    (';', "56 23"),
    ('/', "456 34"),
    ('“', "236"),
    ('”', "356"),
    ('‘', "6 236"),
    ('’', "356 3"),
    ('\'', "3"),
    ('(', "236 3"),
    (')', "6 356"),
    ('{', "236 2"),
    ('}', "5 356"),
    ('[', "236 23"),
    (']', "56 356"),
    ('-', "36"),
    ('―', "36 36"),
    ('—', "36 36"),
    ('–', "36 36"),
    ('~', "4 35"),
    ('∼', "4 35"),
    ('…', "6 6 6"),
    ('%', "46 356"),
    ('+', "26"),
    ('=', "25 25"),
    ('×', "16"),
    ('÷', "34 34"),
    ('*', "35 35"),
];

const NO_CONSONANT: usize = 11;
const VOWEL_A: usize = 0;
const VOWEL_EO: usize = 4;
const VOWEL_YE: usize = 7;
const VOWEL_AE: usize = 1;

#[derive(Debug, Clone, Copy)]
struct Syllable {
    first: usize,
    middle: usize,
    last: usize,
}

fn syllable(letter: char) -> Option<Syllable> {
    let place = u32::from(letter)
        .checked_sub(0xac00)
        .filter(|place| *place < 11_172)? as usize;
    Some(Syllable {
        first: place / 588,
        middle: place % 588 / 28,
        last: place % 28,
    })
}

/// Joins letters that some systems store as separate parts, and remembers where they were.
pub fn joined(text: &str) -> (Vec<char>, Vec<usize>) {
    let (mut letters, mut places): (Vec<char>, Vec<usize>) = (Vec::new(), Vec::new());
    for (place, letter) in text.chars().enumerate() {
        let code = u32::from(letter);
        let merged = letters.last().and_then(|before| {
            let before = u32::from(*before);
            match code {
                0x1161..=0x1175 if (0x1100..=0x1112).contains(&before) => {
                    char::from_u32(0xac00 + (before - 0x1100) * 588 + (code - 0x1161) * 28)
                }
                0x11a8..=0x11c2 => syllable(char::from_u32(before)?)
                    .filter(|syllable| syllable.last == 0)
                    .and_then(|_| char::from_u32(before + code - 0x11a7)),
                _ => None,
            }
        });
        if let (Some(merged), Some(last)) = (merged, letters.last_mut()) {
            *last = merged;
        } else {
            letters.push(letter);
            places.push(place);
        }
    }
    (letters, places)
}

fn write(one: Syllable, next: Option<Syllable>, at: usize, out: &mut Braille) {
    let Syllable {
        first,
        middle,
        last,
    } = one;
    let tense = matches!(first, 1 | 4 | 8 | 10 | 13);
    if (first == 0 || first == 1) && middle == VOWEL_EO && last == 19 {
        out.push(if tense { "6 456 234" } else { "456 234" }, at);
        return;
    }
    let before_vowel = last == 0 && next.is_some_and(|next| next.first == NO_CONSONANT);
    // WHY: with this final consonant the short form of ㅍ would read as another syllable.
    let short = !before_vowel && !(first == 17 && last == 20);
    if middle == VOWEL_A && matches!(first, 0 | 1 | 9 | 10) {
        if tense {
            out.push("6", at);
        }
        out.push(if first < 2 { "1246" } else { "123" }, at);
    } else if middle == VOWEL_A
        && matches!(first, 2 | 3 | 4 | 6 | 7 | 8 | 12 | 13 | 15..=18)
        && short
    {
        out.push(FIRST[first], at);
    } else {
        if first != NO_CONSONANT {
            out.push(FIRST[first], at);
        }
        let sibilant = matches!(first, 9 | 10 | 12 | 13 | 14);
        let found = LAST[last].first().and_then(|part| {
            // WHY: after ㅅ, ㅈ and ㅊ the sign of 영 means 엉, so 셩 has to be spelled out.
            if *part == "2356" && sibilant {
                return (middle == VOWEL_EO).then_some("12456");
            }
            let same = |(vowel, first, _): &&(usize, &str, &str)| *vowel == middle && first == part;
            JOINED.iter().find(same).map(|(_, _, dots)| *dots)
        });
        if let Some(dots) = found {
            out.push(dots, at);
            for part in &LAST[last][1..] {
                out.push(part, at);
            }
            return;
        }
        out.push(MIDDLE[middle], at);
    }
    for part in LAST[last] {
        out.push(part, at);
    }
}

/// Whether two vowels in a row need a sign between them, because they would look like one syllable.
fn parted(one: Syllable, next: Option<Syllable>) -> bool {
    next.is_some_and(|next| {
        one.last == 0
            && next.first == NO_CONSONANT
            && (next.middle == VOWEL_YE
                || (next.middle == VOWEL_AE && matches!(one.middle, 2 | 9 | 13 | 14)))
    })
}

/// Whether a syllable right after a number would read as another digit.
fn looks_like_digit(one: Syllable) -> bool {
    matches!(one.first, 2 | 3 | 6 | 15..=18)
        || (one.first == NO_CONSONANT && one.middle == 13 && one.last == 4)
}

fn foreign(text: &[char], start: usize, out: &mut Braille) -> usize {
    let mut end = start;
    for (at, letter) in text.iter().enumerate().skip(start) {
        if letter.is_ascii_alphabetic() {
            end = at + 1;
        } else if !letter.is_ascii_digit() && *letter != ' ' {
            break;
        }
    }
    out.push("356", start);
    let mut at = start;
    while at < end {
        if text[at].is_ascii_digit() {
            at = latin::number(text, at, out);
            if text.get(at).is_some_and(|next| ('a'..='j').contains(next)) {
                out.push("56", at);
            }
        } else if text[at] == ' ' {
            out.push("", at);
            at += 1;
        } else {
            at = latin::word(text, at, out);
        }
    }
    out.push("256", end - 1);
    end
}

/// Translates Korean text, with English words and numbers in it.
pub fn translate(text: &[char]) -> Braille {
    let mut out = Braille::default();
    let mut at = 0;
    let mut quoted = false;
    while let Some(&current) = text.get(at) {
        if let Some(one) = syllable(current) {
            let begins = at == 0 || syllable(text[at - 1]).is_none();
            let word = WORDS.iter().find(|(word, _)| {
                begins
                    && word
                        .chars()
                        .eq(text[at..].iter().copied().take(word.chars().count()))
            });
            if let Some((word, dots)) = word {
                out.push(dots, at);
                at += word.chars().count();
                continue;
            }
            let next = text.get(at + 1).copied().and_then(syllable);
            write(one, next, at, &mut out);
            if parted(one, next) {
                out.push("36", at);
            }
            at += 1;
        } else if current.is_ascii_digit() {
            at = latin::number(text, at, &mut out);
            let next = text.get(at).copied().and_then(syllable);
            if next.is_some_and(looks_like_digit) {
                out.push("", at);
            }
        } else if current.is_ascii_alphabetic() {
            at = foreign(text, at, &mut out);
        } else {
            let sign = SIGNS.iter().find(|(sign, _)| *sign == current);
            if current.is_whitespace() {
                out.push("", at);
            } else if current == '"' {
                out.push(if quoted { "356" } else { "236" }, at);
                quoted = !quoted;
            } else if let Some((_, dots)) = sign {
                out.push(dots, at);
            } else if let Some(dots) = part(current) {
                out.push("123456", at);
                out.push(dots, at);
            } else if let Some(dots) = latin::sign(current) {
                out.push(dots, at);
            } else {
                out.unknown(current, at);
            }
            at += 1;
        }
    }
    out
}

/// A letter that stands alone, such as ㅋ or ㅏ.
fn part(letter: char) -> Option<&'static str> {
    const ALONE: [(char, &str); 14] = [
        ('ㄱ', "1"),
        ('ㄴ', "25"),
        ('ㄷ', "35"),
        ('ㄹ', "2"),
        ('ㅁ', "26"),
        ('ㅂ', "12"),
        ('ㅅ', "3"),
        ('ㅇ', "2356"),
        ('ㅈ', "13"),
        ('ㅊ', "23"),
        ('ㅋ', "235"),
        ('ㅌ', "236"),
        ('ㅍ', "256"),
        ('ㅎ', "356"),
    ];
    let found = ALONE.iter().find(|(other, _)| *other == letter);
    let vowel = || {
        let place = u32::from(letter).checked_sub(0x314f)?;
        MIDDLE.get(place as usize).copied()
    };
    found.map(|(_, dots)| *dots).or_else(vowel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::dots;

    fn check(text: &str, expected: &str) {
        let found = translate(&joined(text).0);
        let expected: Vec<u8> = dots(expected).collect();
        assert_eq!(found.cells, expected, "{text}");
        assert_eq!(found.cells.len(), found.from.len());
        assert!(found.unknown.is_empty());
    }

    #[test]
    fn syllables_and_their_short_forms() {
        check("안녕하세요", "126 25 14 12456 245 6 1345 346");
        check("가나다", "1246 14 24");
        check("나이", "14 126 135");
        check("사이", "123 135");
        check("다음", "24 126 246 26");
        check("각", "1246 1");
        check("까치", "6 1246 56 135");
        check("라", "5 126");
        check("차", "56 126");
        check("성정청", "6 12456 46 12456 56 12456");
        check("셩", "6 156 2356");
        check("팠다", "145 126 34 24");
        check("났다", "14 34 24");
        check("것이", "456 234 135");
        check("껏", "6 456 234");
        check("없다", "234 12 3 24");
        check("넋", "14 1456 3");
        check("얽", "2345 1");
        check("끊", "6 4 1356 356");
        check("닭", "24 2 1");
        check("의사", "2456 123");
    }

    #[test]
    fn words_and_vowels_that_need_care() {
        check("그래서", "1 234");
        check("그러나 그리고", "1 14  1 136");
        check("쭈그리고", "6 46 134 4 246 5 135 4 136");
        check("아예", "126 36 34");
        check("소화액", "6 136 245 1236 36 1235 1");
    }

    #[test]
    fn numbers_letters_and_signs() {
        check("3개", "3456 14 4 1235");
        check("1년", "3456 1  14 16");
        check("1,000원", "3456 1 2 245 245 245 1234 25");
        check("KBS는", "356 6 6 13 12 234 256 14 1356");
        check("네, 좋아요!", "14 1345 5  46 136 356 126 346 235");
        check("ㅋㅋ", "123456 235 123456 235");
    }

    #[test]
    fn separate_parts_are_joined() {
        check(
            "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}",
            "245 25 4 2346",
        );
        assert_eq!(joined("\u{1112}\u{1161}\u{11ab}a").1, [0, 3]);
        assert_eq!(translate(&['漢']).unknown, ['漢']);
    }
}
