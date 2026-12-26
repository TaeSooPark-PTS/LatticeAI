//! Reads text files that were saved before UTF-8 became usual in Korea.

use std::borrow::Cow;

use encoding_rs::{EUC_KR, UTF_16BE, UTF_16LE};
use lattice_base::pystr::decode_utf8_ignore;

/// How the bytes of a text file were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16,
    /// Windows code page 949, which contains EUC-KR.
    Cp949,
    /// The combining code that DOS word processors wrote.
    Johab,
    /// No encoding fits, so unreadable bytes were replaced.
    Unknown,
}

impl TextEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
            Self::Cp949 => "cp949",
            Self::Johab => "johab",
            Self::Unknown => "unknown",
        }
    }
}

/// The text of a file and the encoding it was read with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText<'a> {
    pub text: Cow<'a, str>,
    pub encoding: TextEncoding,
}

/// Smallest share of common Hangul among the characters outside ASCII.
///
/// Bytes of other languages often form valid codes too, but they turn into Chinese characters
/// and rare syllables.
const MIN_HANGUL_SHARE: f32 = 0.6;

/// Decodes a text file as UTF-8 or UTF-16, and otherwise as the Korean encoding that fits.
///
/// An old encoding is chosen only when every byte belongs to it and the result reads as Korean.
pub fn decode_text(bytes: &[u8]) -> DecodedText<'_> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(UTF_16LE.decode_without_bom_handling(rest));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(UTF_16BE.decode_without_bom_handling(rest));
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let cut = match std::str::from_utf8(body) {
        Ok(text) => {
            return DecodedText {
                text: Cow::Borrowed(text),
                encoding: TextEncoding::Utf8,
            }
        }
        Err(error) => error.error_len().is_none() && error.valid_up_to() > 0,
    };
    let readable_start = std::str::from_utf8(body)
        .err()
        .is_some_and(|error| !body[..error.valid_up_to()].is_ascii());
    if !(cut && readable_start) {
        let candidates = [
            (TextEncoding::Cp949, cp949(body)),
            (TextEncoding::Johab, johab(body)),
        ];
        let best = candidates
            .into_iter()
            .filter_map(|(encoding, text)| {
                let text = text?;
                Some((hangul_share(&text), encoding, text))
            })
            .filter(|(share, ..)| *share >= MIN_HANGUL_SHARE)
            .reduce(|best, next| if next.0 > best.0 { next } else { best });
        if let Some((_, encoding, text)) = best {
            return DecodedText {
                text: Cow::Owned(text),
                encoding,
            };
        }
    }
    DecodedText {
        text: Cow::Owned(String::from_utf8_lossy(body).into_owned()),
        encoding: if cut && readable_start {
            TextEncoding::Utf8
        } else {
            TextEncoding::Unknown
        },
    }
}

/// The text of a file, or `None` when the bytes fit no encoding this module knows.
pub fn readable_text(bytes: &[u8]) -> Option<String> {
    let decoded = decode_text(bytes);
    (decoded.encoding != TextEncoding::Unknown).then(|| decoded.text.into_owned())
}

/// The text of a file, leaving out the bytes that cannot be read.
pub fn lenient_text(bytes: &[u8]) -> String {
    let decoded = decode_text(bytes);
    match decoded.encoding {
        TextEncoding::Utf8 | TextEncoding::Unknown => decode_utf8_ignore(bytes),
        _ => decoded.text.into_owned(),
    }
}

fn utf16(decoded: (Cow<'_, str>, bool)) -> DecodedText<'_> {
    DecodedText {
        text: decoded.0,
        encoding: TextEncoding::Utf16,
    }
}

/// Decodes code page 949, ignoring half a character at the very end of a shortened file.
pub fn cp949(bytes: &[u8]) -> Option<String> {
    let decode = |bytes| {
        EUC_KR
            .decode_without_bom_handling_and_without_replacement(bytes)
            .map(Cow::into_owned)
    };
    decode(bytes).or_else(|| {
        let (last, rest) = bytes.split_last()?;
        (*last >= 0x80).then(|| decode(rest)).flatten()
    })
}

/// The character at a row and cell of KS X 1001, both counted from 1.
pub fn ks_x_1001(row: u8, cell: u8) -> Option<char> {
    if !(1..=94).contains(&row) || !(1..=94).contains(&cell) {
        return None;
    }
    let code = [row + 0xA0, cell + 0xA0];
    let text = EUC_KR.decode_without_bom_handling_and_without_replacement(&code)?;
    text.chars().next()
}

/// The row and cell of a character in KS X 1001, both counted from 1.
pub fn ks_x_1001_place(ch: char) -> Option<(u8, u8)> {
    let mut buffer = [0; 4];
    let (code, _, failed) = EUC_KR.encode(ch.encode_utf8(&mut buffer));
    match *code {
        [row @ 0xA1..=0xFE, cell @ 0xA1..=0xFE] if !failed => Some((row - 0xA0, cell - 0xA0)),
        _ => None,
    }
}

const LEADS: [u8; 19] = [
    2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20,
];
const VOWELS: [u8; 21] = [
    3, 4, 5, 6, 7, 10, 11, 12, 13, 14, 15, 18, 19, 20, 21, 22, 23, 26, 27, 28, 29,
];
const TAILS: [u8; 28] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19, 20, 21, 22, 23, 24, 25, 26, 27,
    28, 29,
];
const LEAD_LETTERS: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
const NO_LEAD: u8 = 1;
const NO_VOWEL: u8 = 2;
const NO_TAIL: u8 = 1;

fn index_of(codes: &[u8], code: u8) -> Option<u32> {
    codes
        .iter()
        .position(|known| *known == code)
        .and_then(|index| u32::try_from(index).ok())
}

fn johab_syllable(code: u16) -> Option<char> {
    let part = |shift: u32| u8::try_from((code >> shift) & 0x1F).ok();
    let (lead, vowel, tail) = (part(10)?, part(5)?, part(0)?);
    match (index_of(&LEADS, lead), index_of(&VOWELS, vowel)) {
        (Some(lead), Some(vowel)) => {
            char::from_u32(0xAC00 + (lead * 21 + vowel) * 28 + index_of(&TAILS, tail)?)
        }
        (Some(lead), None) if vowel == NO_VOWEL && tail == NO_TAIL => {
            LEAD_LETTERS.get(usize::try_from(lead).ok()?).copied()
        }
        (None, Some(vowel)) if lead == NO_LEAD && tail == NO_TAIL => char::from_u32(0x314F + vowel),
        _ => None,
    }
}

fn johab_symbol(lead: u8, trail: u8) -> Option<char> {
    let base = match lead {
        0xD9..=0xDE => (lead - 0xD9) * 2 + 1,
        0xE0..=0xF9 => (lead - 0xE0) * 2 + 42,
        _ => return None,
    };
    let (row, cell) = match trail {
        0x31..=0x7E => (base, trail - 0x30),
        0x91..=0xA0 => (base, trail - 0x91 + 79),
        0xA1..=0xFE => (base + 1, trail - 0xA0),
        _ => return None,
    };
    ks_x_1001(row, cell)
}

/// Decodes the KS X 1001 combining code, ignoring half a character at the very end.
pub fn johab(bytes: &[u8]) -> Option<String> {
    let mut text = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while let [lead, tail @ ..] = rest {
        rest = tail;
        if lead.is_ascii() {
            text.push(char::from(*lead));
            continue;
        }
        let Some((trail, tail)) = tail.split_first() else {
            break;
        };
        rest = tail;
        let known = match lead {
            0x84..=0xD3 => johab_syllable(u16::from_be_bytes([*lead, *trail])),
            _ => johab_symbol(*lead, *trail),
        };
        text.push(known?);
    }
    Some(text)
}

fn hangul_share(text: &str) -> f32 {
    let (mut hangul, mut others) = (0u32, 0u32);
    for ch in text.chars().filter(|ch| !ch.is_ascii()) {
        match ch {
            '가'..='힣' if ks_x_1001_place(ch).is_some() => hangul += 1,
            '\u{3000}'..='\u{303F}' | '\u{2000}'..='\u{2BFF}' | '\u{FF00}'..='\u{FFEF}' | '·' => {}
            _ => others += 1,
        }
    }
    if hangul == 0 {
        return 0.0;
    }
    hangul as f32 / (hangul + others) as f32
}

#[cfg(test)]
mod tests;
