//! Keys of Linux for the keys a chord can name.
//!
//! A chord carries the key numbers of macOS, whatever system it runs on. X11
//! names keys by symbol, and the kernel by number.

use lattice_control_core::chord::{
    KeyChord, FLAG_COMMAND, FLAG_CONTROL, FLAG_FUNCTION, FLAG_OPTION, FLAG_SHIFT,
};
use lattice_harness_api::{HarnessError, HarnessResult};

pub const ESCAPE: u32 = 0xff1b;
/// X11 counts keys from eight.
pub const X11_OFFSET: u32 = 8;

/// One key: its symbol, and its number in the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub symbol: u32,
    pub evdev: u32,
}

const fn key(symbol: u32, evdev: u32) -> Key {
    Key { symbol, evdev }
}

pub const SHIFT: Key = key(0xffe1, 42);

/// Left and right key of each modifier, in the order they go down.
const MODIFIERS: [(u64, Key, Key); 4] = [
    (FLAG_CONTROL, key(0xffe3, 29), key(0xffe4, 97)),
    (FLAG_OPTION, key(0xffe9, 56), key(0xffea, 100)),
    (FLAG_SHIFT, SHIFT, key(0xffe2, 54)),
    (FLAG_COMMAND, key(0xffeb, 125), key(0xffec, 126)),
];

const KEYS: [(u16, u32, u32); 73] = [
    (0, 0x0061, 30),
    (11, 0x0062, 48),
    (8, 0x0063, 46),
    (2, 0x0064, 32),
    (14, 0x0065, 18),
    (3, 0x0066, 33),
    (5, 0x0067, 34),
    (4, 0x0068, 35),
    (34, 0x0069, 23),
    (38, 0x006a, 36),
    (40, 0x006b, 37),
    (37, 0x006c, 38),
    (46, 0x006d, 50),
    (45, 0x006e, 49),
    (31, 0x006f, 24),
    (35, 0x0070, 25),
    (12, 0x0071, 16),
    (15, 0x0072, 19),
    (1, 0x0073, 31),
    (17, 0x0074, 20),
    (32, 0x0075, 22),
    (9, 0x0076, 47),
    (13, 0x0077, 17),
    (7, 0x0078, 45),
    (16, 0x0079, 21),
    (6, 0x007a, 44),
    (29, 0x0030, 11),
    (18, 0x0031, 2),
    (19, 0x0032, 3),
    (20, 0x0033, 4),
    (21, 0x0034, 5),
    (23, 0x0035, 6),
    (22, 0x0036, 7),
    (26, 0x0037, 8),
    (28, 0x0038, 9),
    (25, 0x0039, 10),
    (24, 0x003d, 13),
    (27, 0x002d, 12),
    (33, 0x005b, 26),
    (30, 0x005d, 27),
    (39, 0x0027, 40),
    (41, 0x003b, 39),
    (42, 0x005c, 43),
    (43, 0x002c, 51),
    (44, 0x002f, 53),
    (47, 0x002e, 52),
    (50, 0x0060, 41),
    (36, 0xff0d, 28),
    (48, 0xff09, 15),
    (49, 0x0020, 57),
    (51, 0xff08, 14),
    (53, ESCAPE, 1),
    (117, 0xffff, 111),
    (115, 0xff50, 102),
    (119, 0xff57, 107),
    (116, 0xff55, 104),
    (121, 0xff56, 109),
    (123, 0xff51, 105),
    (126, 0xff52, 103),
    (124, 0xff53, 106),
    (125, 0xff54, 108),
    (122, 0xffbe, 59),
    (120, 0xffbf, 60),
    (99, 0xffc0, 61),
    (118, 0xffc1, 62),
    (96, 0xffc2, 63),
    (97, 0xffc3, 64),
    (98, 0xffc4, 65),
    (100, 0xffc5, 66),
    (101, 0xffc6, 67),
    (109, 0xffc7, 68),
    (103, 0xffc8, 87),
    (111, 0xffc9, 88),
];

/// The modifiers to hold, in the order they go down, and the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strokes {
    pub modifiers: Vec<Key>,
    pub key: Key,
}

/// What to press for `chord`. The function key has no counterpart.
pub fn strokes(chord: KeyChord) -> HarnessResult<Strokes> {
    let key = KEYS
        .iter()
        .find(|(from, _, _)| *from == chord.key_code)
        .filter(|_| chord.flags & FLAG_FUNCTION == 0)
        .map(|(_, symbol, evdev)| key(*symbol, *evdev))
        .ok_or_else(|| HarnessError::unsupported("this key on Linux"))?;
    Ok(Strokes {
        modifiers: MODIFIERS
            .iter()
            .filter(|(flag, _, _)| chord.flags & flag != 0)
            .map(|(_, left, _)| *left)
            .collect(),
        key,
    })
}

/// The key number a chord uses for a symbol.
pub fn chord_code(symbol: u32) -> Option<u16> {
    KEYS.iter()
        .find(|(_, own, _)| *own == symbol)
        .map(|(code, _, _)| *code)
}

/// The modifier flags of a chord, for the symbols that are held down.
pub fn chord_flags(down: impl Fn(u32) -> bool) -> u64 {
    MODIFIERS
        .iter()
        .filter(|(_, left, right)| down(left.symbol) || down(right.symbol))
        .fold(0, |flags, (flag, _, _)| flags | flag)
}

/// The symbol that stands for a character.
pub fn symbol_of(character: char) -> u32 {
    match u32::from(character) {
        code @ (0x20..=0x7e | 0xa0..=0xff) => code,
        code => 0x0100_0000 | code,
    }
}

/// How many whole notches of the wheel turn at least `lines`.
pub fn notches(lines: i32) -> u32 {
    const LINES: u32 = 3;
    lines.unsigned_abs().div_ceil(LINES).min(100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::chord;
    use std::collections::HashSet;

    #[test]
    fn every_key_a_chord_can_name_has_one_linux_key() {
        let names = (b'a'..=b'z').chain(b'0'..=b'9').map(char::from);
        let mut words: Vec<String> = names.map(String::from).collect();
        words.extend((1..=12).map(|n| format!("f{n}")));
        words.extend(
            "= - [ ] ' ; \\ , / . ` return tab space backspace escape forwarddelete \
             home end pageup pagedown left right up down"
                .split_whitespace()
                .map(String::from),
        );
        let (mut symbols, mut numbers) = (HashSet::new(), HashSet::new());
        for word in &words {
            let code = chord::key_code(word).expect("named key");
            let pressed = strokes(KeyChord {
                key_code: code,
                flags: 0,
            })
            .expect(word);
            assert!(symbols.insert(pressed.key.symbol), "{word} shares a symbol");
            assert!(numbers.insert(pressed.key.evdev), "{word} shares a number");
            assert_eq!(chord_code(pressed.key.symbol), Some(code));
        }
        assert_eq!(words.len(), KEYS.len());
    }

    #[test]
    fn modifiers_go_down_in_a_fixed_order() {
        let chord = KeyChord::parse("shift+ctrl+alt+z").expect("chord");
        let strokes = strokes(chord).expect("keys");
        let symbols: Vec<u32> = strokes.modifiers.iter().map(|key| key.symbol).collect();
        assert_eq!(symbols, [0xffe3, 0xffe9, 0xffe1]);
        assert_eq!(strokes.key, key(0x7a, 44));
        assert_eq!(
            chord_flags(|symbol| symbol == 0xffe4 || symbol == 0xffeb),
            FLAG_CONTROL | FLAG_COMMAND
        );
    }

    #[test]
    fn characters_outside_latin_have_symbols_of_their_own() {
        assert_eq!(symbol_of('a'), 0x61);
        assert_eq!(symbol_of('é'), 0xe9);
        assert_eq!(symbol_of('한'), 0x0100_d55c);
    }

    #[test]
    fn the_wheel_turns_in_whole_notches() {
        assert_eq!([0, 1, -3, 7].map(notches), [0, 1, 1, 3]);
    }
}
