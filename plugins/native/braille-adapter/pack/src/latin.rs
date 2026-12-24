//! Letters, digits and signs of Unified English Braille, without contractions.

use crate::cell::Braille;

const LETTERS: [&str; 26] = [
    "1", "12", "14", "145", "15", "124", "1245", "125", "24", "245", "13", "123", "134", "1345",
    "135", "1234", "12345", "1235", "234", "2345", "136", "1236", "2456", "1346", "13456", "1356",
];

const SIGNS: [(char, &str); 37] = [
    (',', "2"),
    ('.', "256"),
    ('?', "236"),
    ('!', "235"),
    (':', "25"),
    (';', "23"),
    ('-', "36"),
    ('\'', "3"),
    ('’', "3"),
    ('‘', "6 236"),
    ('“', "236"),
    ('”', "356"),
    ('(', "5 126"),
    (')', "5 345"),
    ('[', "46 126"),
    (']', "46 345"),
    ('{', "456 126"),
    ('}', "456 345"),
    ('/', "456 34"),
    ('\\', "456 16"),
    ('@', "4 1"),
    ('&', "4 12346"),
    ('%', "46 356"),
    ('#', "456 1456"),
    ('*', "5 35"),
    ('+', "5 235"),
    ('=', "5 2356"),
    ('_', "46 36"),
    ('$', "4 234"),
    ('€', "4 15"),
    ('£', "4 123"),
    ('<', "4 126"),
    ('>', "4 345"),
    ('~', "4 35"),
    ('—', "6 36"),
    ('–', "36"),
    ('…', "256 256 256"),
];

pub fn letter(letter: char) -> Option<&'static str> {
    let letter = letter.to_ascii_lowercase();
    let place = u32::from(letter).checked_sub(u32::from('a'))?;
    LETTERS.get(place as usize).copied()
}

/// A digit without the number sign.
pub fn digit(digit: char) -> Option<&'static str> {
    match digit {
        '0' => Some("245"),
        '1'..='9' => letter(char::from(b'a' + digit as u8 - b'1')),
        _ => None,
    }
}

/// Writes a number with one sign before it and gives the place after it.
pub fn number(text: &[char], start: usize, out: &mut Braille) -> usize {
    out.push("3456", start);
    let mut at = start;
    while let Some(current) = text.get(at) {
        let follows = text.get(at + 1).is_some_and(char::is_ascii_digit);
        match (digit(*current), current) {
            (Some(dots), _) => out.push(dots, at),
            (None, '.') if follows => out.push("256", at),
            (None, ',') if follows => out.push("2", at),
            _ => break,
        }
        at += 1;
    }
    at
}

/// Writes letters and gives the place after them. Whole words in capitals get one sign.
pub fn word(text: &[char], start: usize, out: &mut Braille) -> usize {
    let length = text[start..].iter().take_while(|c| c.is_ascii_alphabetic());
    let end = start + length.count();
    let capitals = end - start > 1 && text[start..end].iter().all(char::is_ascii_uppercase);
    if capitals {
        out.push("6 6", start);
    }
    for (at, current) in text.iter().enumerate().take(end).skip(start) {
        if current.is_ascii_uppercase() && !capitals {
            out.push("6", at);
        }
        out.push(letter(*current).unwrap_or(""), at);
    }
    end
}

pub fn sign(sign: char) -> Option<&'static str> {
    let found = SIGNS.iter().find(|(other, _)| *other == sign);
    found.map(|(_, dots)| *dots)
}

/// Translates English text.
pub fn translate(text: &[char]) -> Braille {
    let mut out = Braille::default();
    let mut at = 0;
    let mut quoted = false;
    while let Some(&current) = text.get(at) {
        if current.is_ascii_digit() {
            at = number(text, at, &mut out);
            // WHY: the first ten letters look like digits, so right after a number they need a sign.
            if text.get(at).is_some_and(|next| ('a'..='j').contains(next)) {
                out.push("56", at);
            }
            continue;
        }
        if current.is_ascii_alphabetic() {
            at = word(text, at, &mut out);
            continue;
        }
        if current.is_whitespace() {
            out.push("", at);
        } else if current == '"' {
            out.push(if quoted { "356" } else { "236" }, at);
            quoted = !quoted;
        } else if let Some(dots) = sign(current) {
            out.push(dots, at);
        } else {
            out.unknown(current, at);
        }
        at += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::shown;

    fn read(text: &str) -> String {
        shown(&translate(&text.chars().collect::<Vec<_>>()).cells)
    }

    #[test]
    fn english_follows_the_unified_code() {
        assert_eq!(read("Hello, world!"), "⠠⠓⠑⠇⠇⠕⠂⠀⠺⠕⠗⠇⠙⠖");
        assert_eq!(read("USB 3.5"), "⠠⠠⠥⠎⠃⠀⠼⠉⠲⠑");
        assert_eq!(read("4b 4x"), "⠼⠙⠰⠃⠀⠼⠙⠭");
        assert_eq!(read("\"a\" (b)"), "⠦⠁⠴⠀⠐⠣⠃⠐⠜");
        assert_eq!(read("1,000"), "⠼⠁⠂⠚⠚⠚");
    }
}
