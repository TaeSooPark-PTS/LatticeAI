use lattice_harness_api::{HarnessError, HarnessResult};

pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CONTROL: u64 = 0x0004_0000;
pub const FLAG_OPTION: u64 = 0x0008_0000;
pub const FLAG_COMMAND: u64 = 0x0010_0000;
pub const FLAG_FUNCTION: u64 = 0x0080_0000;
pub const MODIFIER_MASK: u64 = FLAG_SHIFT | FLAG_CONTROL | FLAG_OPTION | FLAG_COMMAND;
pub const TYPE_CHUNK_UTF16: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub key_code: u16,
    pub flags: u64,
}

impl KeyChord {
    pub fn matches(&self, key_code: u16, flags: u64) -> bool {
        self.key_code == key_code && (flags & MODIFIER_MASK) == (self.flags & MODIFIER_MASK)
    }

    pub fn parse(chord: &str) -> HarnessResult<Self> {
        let parts: Vec<String> = chord
            .split('+')
            .map(|part| part.trim().to_string())
            .collect();
        parse_chord(&parts)
    }
}

pub fn modifier_flag(name: &str) -> Option<u64> {
    match name.to_ascii_lowercase().as_str() {
        "shift" => Some(FLAG_SHIFT),
        "control" | "ctrl" => Some(FLAG_CONTROL),
        "option" | "opt" | "alt" => Some(FLAG_OPTION),
        "command" | "cmd" | "meta" | "super" => Some(FLAG_COMMAND),
        "fn" | "function" => Some(FLAG_FUNCTION),
        _ => None,
    }
}

pub fn key_code(name: &str) -> Option<u16> {
    let lower = name.to_ascii_lowercase();
    let code = match lower.as_str() {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" | "equal" => 24,
        "9" => 25,
        "7" => 26,
        "-" | "minus" => 27,
        "8" => 28,
        "0" => 29,
        "]" => 30,
        "o" => 31,
        "u" => 32,
        "[" => 33,
        "i" => 34,
        "p" => 35,
        "return" | "enter" => 36,
        "l" => 37,
        "j" => 38,
        "'" | "quote" => 39,
        "k" => 40,
        ";" | "semicolon" => 41,
        "\\" | "backslash" => 42,
        "," | "comma" => 43,
        "/" | "slash" => 44,
        "n" => 45,
        "m" => 46,
        "." | "period" => 47,
        "tab" => 48,
        "space" => 49,
        "`" | "grave" => 50,
        "backspace" | "delete" => 51,
        "escape" | "esc" => 53,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f3" => 99,
        "f8" => 100,
        "f9" => 101,
        "f11" => 103,
        "f10" => 109,
        "f12" => 111,
        "home" => 115,
        "pageup" => 116,
        "forwarddelete" => 117,
        "f4" => 118,
        "end" => 119,
        "f2" => 120,
        "pagedown" => 121,
        "f1" => 122,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => return None,
    };
    Some(code)
}

pub fn parse_chord(parts: &[String]) -> HarnessResult<KeyChord> {
    let mut flags = 0u64;
    let mut key = None;
    for part in parts {
        if part.is_empty() {
            return Err(HarnessError::invalid("empty key in chord"));
        }
        if let Some(flag) = modifier_flag(part) {
            flags |= flag;
            continue;
        }
        let code = key_code(part)
            .ok_or_else(|| HarnessError::invalid(format!("unknown key {part:?} in chord")))?;
        if key.replace(code).is_some() {
            return Err(HarnessError::invalid(format!(
                "chord {parts:?} names more than one non-modifier key"
            )));
        }
    }
    let key_code =
        key.ok_or_else(|| HarnessError::invalid(format!("chord {parts:?} has no key")))?;
    Ok(KeyChord { key_code, flags })
}

pub fn utf16_chunks(text: &str) -> Vec<Vec<u16>> {
    let mut chunks = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    let mut buffer = [0u16; 2];
    for character in text.chars() {
        let encoded = character.encode_utf16(&mut buffer);
        if current.len() + encoded.len() > TYPE_CHUNK_UTF16 {
            chunks.push(std::mem::take(&mut current));
        }
        current.extend_from_slice(encoded);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_parse_into_one_key_and_modifier_flags() {
        let chord = KeyChord::parse("Control+Option+Command+Escape").expect("chord");
        assert_eq!(chord.key_code, 53);
        assert_eq!(chord.flags, FLAG_CONTROL | FLAG_OPTION | FLAG_COMMAND);
        assert!(chord.matches(53, FLAG_CONTROL | FLAG_OPTION | FLAG_COMMAND | 0x100));
        assert!(!chord.matches(53, FLAG_CONTROL | FLAG_COMMAND));
        assert!(!chord.matches(12, chord.flags));
        assert!(KeyChord::parse("cmd+shift").is_err());
        assert!(KeyChord::parse("cmd+a+b").is_err());
        assert!(KeyChord::parse("cmd+nope").is_err());
        assert_eq!(
            parse_chord(&["cmd".to_string(), "v".to_string()]).expect("paste"),
            KeyChord {
                key_code: 9,
                flags: FLAG_COMMAND
            }
        );
    }

    #[test]
    fn typed_text_is_chunked_without_splitting_surrogate_pairs() {
        let text = format!("{}😀", "a".repeat(19));
        let chunks = utf16_chunks(&text);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 19);
        assert_eq!(chunks[1].len(), 2);
        assert!(utf16_chunks("").is_empty());
        let joined: Vec<u16> = chunks.concat();
        assert_eq!(String::from_utf16(&joined).expect("utf16"), text);
    }
}
