//! Key numbers of Windows for the keys a chord can name.
//!
//! A chord carries the key numbers of macOS, whatever system it runs on.

use lattice_control_core::chord::{
    KeyChord, FLAG_COMMAND, FLAG_CONTROL, FLAG_FUNCTION, FLAG_OPTION, FLAG_SHIFT,
};
use lattice_harness_api::{HarnessError, HarnessResult};

pub const SHIFT: u16 = 0x10;
pub const CONTROL: u16 = 0x11;
pub const ALT: u16 = 0x12;
pub const ESCAPE: u16 = 0x1B;
pub const LEFT_WIN: u16 = 0x5B;
pub const RIGHT_WIN: u16 = 0x5C;
/// The key that stands for a typed character without a key of its own.
pub const PACKET: u16 = 0xE7;

const MODIFIERS: [(u64, u16); 4] = [
    (FLAG_CONTROL, CONTROL),
    (FLAG_OPTION, ALT),
    (FLAG_SHIFT, SHIFT),
    (FLAG_COMMAND, LEFT_WIN),
];

const KEYS: [(u16, u16); 73] = [
    (0, 0x41),
    (11, 0x42),
    (8, 0x43),
    (2, 0x44),
    (14, 0x45),
    (3, 0x46),
    (5, 0x47),
    (4, 0x48),
    (34, 0x49),
    (38, 0x4A),
    (40, 0x4B),
    (37, 0x4C),
    (46, 0x4D),
    (45, 0x4E),
    (31, 0x4F),
    (35, 0x50),
    (12, 0x51),
    (15, 0x52),
    (1, 0x53),
    (17, 0x54),
    (32, 0x55),
    (9, 0x56),
    (13, 0x57),
    (7, 0x58),
    (16, 0x59),
    (6, 0x5A),
    (29, 0x30),
    (18, 0x31),
    (19, 0x32),
    (20, 0x33),
    (21, 0x34),
    (23, 0x35),
    (22, 0x36),
    (26, 0x37),
    (28, 0x38),
    (25, 0x39),
    (24, 0xBB),
    (27, 0xBD),
    (33, 0xDB),
    (30, 0xDD),
    (39, 0xDE),
    (41, 0xBA),
    (42, 0xDC),
    (43, 0xBC),
    (44, 0xBF),
    (47, 0xBE),
    (50, 0xC0),
    (36, 0x0D),
    (48, 0x09),
    (49, 0x20),
    (51, 0x08),
    (53, ESCAPE),
    (117, 0x2E),
    (115, 0x24),
    (119, 0x23),
    (116, 0x21),
    (121, 0x22),
    (123, 0x25),
    (126, 0x26),
    (124, 0x27),
    (125, 0x28),
    (122, 0x70),
    (120, 0x71),
    (99, 0x72),
    (118, 0x73),
    (96, 0x74),
    (97, 0x75),
    (98, 0x76),
    (100, 0x77),
    (101, 0x78),
    (109, 0x79),
    (103, 0x7A),
    (111, 0x7B),
];

/// The modifiers to hold, in the order they go down, and the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strokes {
    pub modifiers: Vec<u16>,
    pub key: u16,
}

/// What to press for `chord`. The function key has no counterpart.
pub fn strokes(chord: KeyChord) -> HarnessResult<Strokes> {
    let key = KEYS
        .iter()
        .find(|(from, _)| *from == chord.key_code)
        .filter(|_| chord.flags & FLAG_FUNCTION == 0)
        .map(|(_, to)| *to)
        .ok_or_else(|| HarnessError::unsupported("this key on Windows"))?;
    Ok(Strokes {
        modifiers: MODIFIERS
            .iter()
            .filter(|(flag, _)| chord.flags & flag != 0)
            .map(|(_, key)| *key)
            .collect(),
        key,
    })
}

/// The key number a chord uses for a key of Windows.
pub fn chord_code(key: u16) -> Option<u16> {
    KEYS.iter()
        .find(|(_, windows)| *windows == key)
        .map(|(code, _)| *code)
}

/// The modifier flags of a chord, read key by key with `down`.
pub fn chord_flags(down: impl Fn(u16) -> bool) -> u64 {
    MODIFIERS
        .iter()
        .filter(|(_, key)| down(*key) || (*key == LEFT_WIN && down(RIGHT_WIN)))
        .fold(0, |flags, (flag, _)| flags | flag)
}

/// Whether Windows expects the prefix of the grey keys with this key.
pub fn is_extended(key: u16) -> bool {
    matches!(
        key,
        0x21..=0x28 | 0x2D | 0x2E | LEFT_WIN | RIGHT_WIN | 0xA3 | 0xA5
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::chord;
    use std::collections::HashSet;

    #[test]
    fn every_key_a_chord_can_name_has_one_windows_key() {
        let names = (b'a'..=b'z').chain(b'0'..=b'9').map(char::from);
        let mut words: Vec<String> = names.map(String::from).collect();
        words.extend((1..=12).map(|n| format!("f{n}")));
        words.extend(
            "= - [ ] ' ; \\ , / . ` return tab space backspace escape forwarddelete \
             home end pageup pagedown left right up down"
                .split_whitespace()
                .map(String::from),
        );
        let mut seen = HashSet::new();
        for word in &words {
            let code = chord::key_code(word).expect("named key");
            let pressed = strokes(KeyChord {
                key_code: code,
                flags: 0,
            })
            .expect(word);
            assert!(seen.insert(pressed.key), "{word} shares a key");
            assert_eq!(chord_code(pressed.key), Some(code));
        }
    }

    #[test]
    fn modifiers_go_down_in_a_fixed_order() {
        let chord = KeyChord::parse("shift+ctrl+alt+z").expect("chord");
        assert_eq!(
            strokes(chord).expect("keys"),
            Strokes {
                modifiers: vec![CONTROL, ALT, SHIFT],
                key: 0x5A
            }
        );
        let function = KeyChord {
            flags: FLAG_FUNCTION,
            ..chord
        };
        assert!(strokes(function).is_err());
    }

    #[test]
    fn held_modifiers_read_back_as_the_flags_of_a_chord() {
        let flags = chord_flags(|key| key == CONTROL || key == RIGHT_WIN);
        assert_eq!(flags, FLAG_CONTROL | FLAG_COMMAND);
        assert!(is_extended(0x25) && !is_extended(0x41));
    }
}
