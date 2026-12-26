//! Reads Korean PDF fonts that carry no `ToUnicode` map.

use std::sync::LazyLock;

use lattice_text::legacy::{cp949, johab, ks_x_1001, ks_x_1001_place};

const FIRST_SYMBOL: u16 = 101;
const FIRST_SYLLABLE: u16 = 1086;
const FIRST_HANJA: u16 = 3436;
const LAST_HANJA: u16 = 8055;
const FIRST_NARROW: u16 = 8094;
const FIRST_RARE: u16 = 9333;
const CELLS: u16 = 94;
const FIRST_SYLLABLE_ROW: u8 = 16;
const FIRST_HANJA_ROW: u8 = 42;

/// Symbols of `Adobe-Korea1` in order: rows 1 to 12 of KS X 1001 as published in 1992.
static SYMBOLS: LazyLock<Vec<char>> = LazyLock::new(|| {
    (1..=12)
        .flat_map(|row| (1..=94).map(move |cell| (row, cell)))
        .filter(|place| *place != (4, 52) && !(place.0 == 2 && place.1 > 69))
        .filter_map(|(row, cell)| ks_x_1001(row, cell))
        .collect()
});

/// Chinese characters of KS X 1001, without the second and later readings of the same one.
static HANJA: LazyLock<Vec<char>> = LazyLock::new(|| {
    (FIRST_HANJA_ROW..=93)
        .flat_map(|row| (1..=94).filter_map(move |cell| ks_x_1001(row, cell)))
        .filter(|hanja| !('\u{F900}'..='\u{FAFF}').contains(hanja))
        .collect()
});

/// Syllables that KS X 1001 leaves out, in the order of their code points.
static RARE_SYLLABLES: LazyLock<Vec<char>> = LazyLock::new(|| {
    ('가'..='힣')
        .filter(|syllable| ks_x_1001_place(*syllable).is_none())
        .collect()
});

fn syllable(index: u16) -> Option<char> {
    let row = FIRST_SYLLABLE_ROW + u8::try_from(index / CELLS).ok()?;
    ks_x_1001(row, u8::try_from(index % CELLS).ok()? + 1)
}

fn ascii(index: u16) -> Option<char> {
    u8::try_from(index + 0x20).ok().map(char::from)
}

/// The character that a glyph number of the `Adobe-Korea1` collection stands for.
pub fn character(cid: u16) -> Option<char> {
    match cid {
        1..=95 => ascii(cid - 1),
        96 => Some('₩'),
        97 => Some('‐'),
        98 => Some('©'),
        FIRST_SYMBOL..FIRST_SYLLABLE => SYMBOLS.get(usize::from(cid - FIRST_SYMBOL)).copied(),
        FIRST_SYLLABLE..FIRST_HANJA => syllable(cid - FIRST_SYLLABLE),
        FIRST_NARROW..8189 => ascii(cid - FIRST_NARROW),
        FIRST_HANJA..=LAST_HANJA => HANJA.get(usize::from(cid - FIRST_HANJA)).copied(),
        FIRST_RARE.. => RARE_SYLLABLES.get(usize::from(cid - FIRST_RARE)).copied(),
        _ => None,
    }
}

/// The glyph number of a character, for looking up its width.
fn glyph(ch: char, narrow: bool) -> Option<u16> {
    if (' '..='~').contains(&ch) {
        let first = if narrow { FIRST_NARROW } else { 1 };
        return Some(u16::try_from(u32::from(ch) - 0x20).ok()? + first);
    }
    if let Some((row, cell)) = ks_x_1001_place(ch) {
        let numbered = |list: &[char], first: u16| {
            let index = list.iter().position(|known| *known == ch)?;
            u16::try_from(index).ok().map(|index| index + first)
        };
        return if row >= FIRST_HANJA_ROW {
            numbered(&HANJA, FIRST_HANJA)
        } else if row >= FIRST_SYLLABLE_ROW {
            let rows = u16::from(row - FIRST_SYLLABLE_ROW);
            Some(FIRST_SYLLABLE + rows * CELLS + u16::from(cell) - 1)
        } else {
            numbered(&SYMBOLS, FIRST_SYMBOL)
        };
    }
    let index = RARE_SYLLABLES.binary_search(&ch).ok()?;
    u16::try_from(index).ok().map(|index| index + FIRST_RARE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codes {
    Cid,
    Utf16,
    Cp949,
    Johab,
}

/// How the strings of a Korean font are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KoreanCodes {
    codes: Codes,
    narrow: bool,
}

impl KoreanCodes {
    /// Two-byte glyph numbers of the `Adobe-Korea1` collection.
    pub const CID: Self = Self {
        codes: Codes::Cid,
        narrow: false,
    };

    /// The predefined encodings of the PDF standard for Korean.
    pub fn named(name: &[u8]) -> Option<Self> {
        let codes = match name {
            b"UniKS-UCS2-H" | b"UniKS-UCS2-V" | b"UniKS-UTF16-H" | b"UniKS-UTF16-V" => Codes::Utf16,
            b"KSCms-UHC-H" | b"KSCms-UHC-V" | b"KSCms-UHC-HW-H" | b"KSCms-UHC-HW-V"
            | b"KSC-EUC-H" | b"KSC-EUC-V" | b"KSCpc-EUC-H" | b"KSCpc-EUC-V" => Codes::Cp949,
            b"KSC-Johab-H" | b"KSC-Johab-V" => Codes::Johab,
            _ => return None,
        };
        let narrow = name.starts_with(b"KSC-EUC") || name.starts_with(b"KSCms-UHC-HW");
        Some(Self { codes, narrow })
    }

    pub fn decode(self, bytes: &[u8]) -> Option<String> {
        match self.codes {
            Codes::Cid => Some(
                pairs(bytes)
                    .map(|cid| character(cid).unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect(),
            ),
            Codes::Utf16 => Some(
                char::decode_utf16(pairs(bytes))
                    .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect(),
            ),
            Codes::Cp949 => cp949(bytes),
            Codes::Johab => johab(bytes),
        }
    }

    /// The glyph numbers of a string, with `None` for a character outside the collection.
    pub fn glyphs(self, bytes: &[u8]) -> Vec<Option<u16>> {
        if self.codes == Codes::Cid {
            return pairs(bytes).map(Some).collect();
        }
        self.decode(bytes)
            .into_iter()
            .flat_map(|text| text.chars().collect::<Vec<_>>())
            .map(|ch| glyph(ch, self.narrow))
            .collect()
    }
}

fn pairs(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.chunks(2).map(|pair| {
        pair.iter()
            .fold(0, |code, byte| code << 8 | u16::from(*byte))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_numbers_follow_the_published_collection() {
        for (cid, ch) in [
            (1, ' '),
            (34, 'A'),
            (61, '\\'),
            (95, '~'),
            (101, '\u{3000}'),
            (201, 'ˇ'),
            (264, '！'),
            (408, 'ㅣ'),
            (409, 'ㅥ'),
            (519, '─'),
            (1020, 'А'),
            (1053, 'а'),
            (1085, 'я'),
            (1086, '가'),
            (1914, '명'),
            (3435, '힝'),
            (3436, '伽'),
            (3577, '鎧'),
            (8055, '詰'),
            (9333, '갂'),
            (18154, '힣'),
        ] {
            assert_eq!(character(cid), Some(ch), "{cid}");
        }
        assert_eq!(character(0), None);
        assert_eq!(character(9000), None);
        assert_eq!(character(18155), None);
    }

    #[test]
    fn every_syllable_has_one_glyph_number() {
        for ch in ('가'..='힣').chain(' '..='~') {
            assert_eq!(glyph(ch, false).and_then(character), Some(ch));
            assert_eq!(glyph(ch, true).and_then(character), Some(ch));
        }
    }

    #[test]
    fn named_encodings_give_text_and_glyph_numbers() {
        let codes = KoreanCodes::named(b"KSCms-UHC-H").unwrap();
        assert_eq!(codes.decode(b"\xC7\xA5 A").as_deref(), Some("표 A"));
        assert_eq!(
            codes.glyphs(b"\xC7\xA5 A"),
            [glyph('표', false), Some(1), Some(34)]
        );
        let codes = KoreanCodes::named(b"UniKS-UCS2-H").unwrap();
        assert_eq!(codes.decode(b"\xD4\x5C\x00A").as_deref(), Some("표A"));
        let codes = KoreanCodes::named(b"KSC-EUC-H").unwrap();
        assert_eq!(codes.glyphs(b"A"), [Some(8127)]);
        assert_eq!(KoreanCodes::named(b"UniJIS-UCS2-H"), None);
    }
}
