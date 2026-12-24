//! Finds the key that types a character in the layout that the compositor
//! describes. Characters that need more than Shift are left out.

use std::collections::HashMap;

/// The kernel counts keys from zero, and layouts from eight.
const OFFSET: u32 = 8;
const NAMED: [(&str, char); 33] = [
    ("space", ' '),
    ("exclam", '!'),
    ("quotedbl", '"'),
    ("numbersign", '#'),
    ("dollar", '$'),
    ("percent", '%'),
    ("ampersand", '&'),
    ("apostrophe", '\''),
    ("parenleft", '('),
    ("parenright", ')'),
    ("asterisk", '*'),
    ("plus", '+'),
    ("comma", ','),
    ("minus", '-'),
    ("period", '.'),
    ("slash", '/'),
    ("colon", ':'),
    ("semicolon", ';'),
    ("less", '<'),
    ("equal", '='),
    ("greater", '>'),
    ("question", '?'),
    ("at", '@'),
    ("bracketleft", '['),
    ("backslash", '\\'),
    ("bracketright", ']'),
    ("asciicircum", '^'),
    ("underscore", '_'),
    ("grave", '`'),
    ("braceleft", '{'),
    ("bar", '|'),
    ("braceright", '}'),
    ("asciitilde", '~'),
];

/// A key as the kernel counts it, and whether Shift goes with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub key: u32,
    pub shift: bool,
}

/// The characters of one layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    strokes: HashMap<char, Stroke>,
}

fn character(name: &str) -> Option<char> {
    let mut letters = name.chars();
    match (letters.next(), letters.next()) {
        (Some(only), None) if only.is_ascii_alphanumeric() => return Some(only),
        _ => {}
    }
    if let Some((_, own)) = NAMED.iter().find(|(own, _)| *own == name) {
        return Some(*own);
    }
    let digits = name.strip_prefix('U').filter(|rest| rest.len() >= 4)?;
    u32::from_str_radix(digits, 16)
        .ok()
        .and_then(char::from_u32)
        .filter(|found| !found.is_control())
}

/// The part between the braces after `name`.
fn section<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rest = &text[text.find(name)?..];
    let start = rest.find('{')? + 1;
    let mut depth = 1usize;
    for (at, letter) in rest[start..].char_indices() {
        match letter {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(&rest[start..start + at]);
        }
    }
    None
}

fn key_name(text: &str) -> Option<(&str, &str)> {
    let (_, rest) = text.split_once('<')?;
    rest.split_once('>')
}

/// The symbols that one key has in `group`. A key with fewer groups than the
/// layout starts again with its first.
fn symbols(body: &str, group: usize) -> Option<Vec<&str>> {
    let list = |text: &'_ str| -> Option<(usize, usize)> {
        let start = text.find('[')? + 1;
        Some((start, start + text[start..].find(']')?))
    };
    let groups: Vec<&str> = if body.contains("symbols[") {
        body.split("symbols[")
            .skip(1)
            .filter_map(|part| part.split_once("]=").map(|(_, rest)| rest))
            .filter_map(|rest| list(rest).map(|(start, end)| &rest[start..end]))
            .collect()
    } else if body.contains("actions[") {
        Vec::new()
    } else {
        body.split("],")
            .filter_map(|part| part.rsplit_once('[').map(|(_, rest)| rest))
            .map(|rest| rest.trim_end().trim_end_matches(']'))
            .collect()
    };
    groups
        .get(group.checked_rem(groups.len())?)
        .map(|list| list.split(',').map(str::trim).collect())
}

impl Layout {
    /// Reads the description of a layout. `group` is the language in use.
    pub fn read(text: &str, group: usize) -> Option<Self> {
        let codes: HashMap<&str, u32> = section(text, "xkb_keycodes")?
            .split(';')
            .filter(|line| !line.contains("alias"))
            .filter_map(|line| {
                let (name, rest) = key_name(line)?;
                let code: u32 = rest.trim().strip_prefix('=')?.trim().parse().ok()?;
                Some((name, code.checked_sub(OFFSET)?))
            })
            .collect();
        let mut strokes: HashMap<char, Stroke> = HashMap::new();
        for line in section(text, "xkb_symbols")?.split("\tkey ").skip(1) {
            let Some((name, rest)) = key_name(line) else {
                continue;
            };
            let body = rest
                .split_once('{')
                .and_then(|(_, rest)| rest.rsplit_once('}'))
                .map(|(body, _)| body);
            let found = body.and_then(|body| symbols(body, group));
            let (Some(key), Some(names)) = (codes.get(name), found) else {
                continue;
            };
            if name.starts_with("KP") {
                continue;
            }
            for (name, shift) in names.into_iter().zip([false, true]) {
                if let Some(character) = character(name) {
                    let stroke = Stroke { key: *key, shift };
                    let known = strokes.entry(character).or_insert(stroke);
                    if known.shift && !shift {
                        *known = stroke;
                    }
                }
            }
        }
        (!strokes.is_empty()).then_some(Self { strokes })
    }

    pub fn stroke(&self, character: char) -> Option<Stroke> {
        self.strokes.get(&character).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = r#"xkb_keymap {
xkb_keycodes "(unnamed)" {
	minimum = 8;
	<AE01>               = 10;
	<AE02>               = 11;
	<AD06>               = 29;
	<AB01>               = 52;
	<KP1>                = 87;
	alias <LatY>         = <AD06>;
};
xkb_types "(unnamed)" { type "ONE_LEVEL" { modifiers= none; }; };
xkb_symbols "(unnamed)" {
	key <AE01>               {	[               1,          exclam ] };
	key <AE02>               {
		symbols[Group1]= [               2,              at ],
		symbols[Group2]= [               2,        quotedbl,     twosuperior ]
	};
	key <AD06>               {
		type[Group1]= "ALPHABETIC",
		type[Group2]= "FOUR_LEVEL",
		symbols[Group1]= [               y,               Y ],
		symbols[Group2]= [               z,               Z,           U20AC ]
	};
	key <AB01>               {
		type= "ALPHABETIC",
		symbols[Group1]= [           U0436,           U0416 ]
	};
	key <KP1>                {	[          KP_End,               1 ] };
};
};"#;

    fn stroke(key: u32, shift: bool) -> Option<Stroke> {
        Some(Stroke { key, shift })
    }

    #[test]
    fn a_character_is_found_with_and_without_shift() {
        let layout = Layout::read(TWO, 0).expect("layout");
        assert_eq!(layout.stroke('1'), stroke(2, false));
        assert_eq!(layout.stroke('!'), stroke(2, true));
        assert_eq!(layout.stroke('@'), stroke(3, true));
        assert_eq!(layout.stroke('y'), stroke(21, false));
        assert_eq!(layout.stroke('ж'), stroke(44, false));
        assert_eq!(layout.stroke('z'), None);
        assert_eq!(layout.stroke('한'), None);
    }

    #[test]
    fn the_language_in_use_decides_and_more_than_shift_is_left_out() {
        let layout = Layout::read(TWO, 1).expect("layout");
        assert_eq!(layout.stroke('Z'), stroke(21, true));
        assert_eq!(layout.stroke('"'), stroke(3, true));
        assert_eq!(layout.stroke('@'), None);
        assert_eq!(layout.stroke('€'), None);
        assert_eq!(layout.stroke('!'), stroke(2, true));
    }

    #[test]
    fn a_description_that_is_cut_off_gives_no_wrong_key() {
        let whole = Layout::read(TWO, 0).expect("layout");
        for end in 0..TWO.len() {
            let Some(part) = TWO.get(..end).and_then(|part| Layout::read(part, 0)) else {
                continue;
            };
            for (character, stroke) in &part.strokes {
                assert_eq!(whole.stroke(*character), Some(*stroke));
            }
        }
        assert_eq!(Layout::read("", 0), None);
    }
}
