//! Measures text with widths that are not smaller than those of the usual sans-serif fonts.

const EMU_PER_POINT: f64 = 12_700.0;
const SAFETY: f64 = 1.04;
pub(super) const LINE_HEIGHT: f64 = 1.3;
/// The space above a paragraph, as a share of its size.
pub(super) const PARAGRAPH_GAP: f64 = 0.4;

/// A place for text, in the units of the file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Frame {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

impl Frame {
    pub const fn new(x: i64, y: i64, width: i64, height: i64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

pub(super) fn points(emu: i64) -> f64 {
    emu as f64 / EMU_PER_POINT
}

fn em(c: char) -> f64 {
    match c {
        '\u{300}'..='\u{36f}' | '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}' => 0.0,
        'i' | 'j' | 'l' | '\'' | '|' => 0.27,
        'f' | 't' | 'I' | ' ' | '.' | ',' | ':' | ';' | '!' | '/' | '\\' | '[' | ']' => 0.29,
        'r' | '(' | ')' | '-' | '`' | '"' => 0.36,
        'm' | 'M' => 0.87,
        'w' => 0.78,
        'W' | '%' | '@' => 1.02,
        'C' | 'D' | 'G' | 'H' | 'N' | 'O' | 'Q' | 'R' | 'U' => 0.78,
        'A'..='Z' | '&' => 0.7,
        ' '..='~' => 0.6,
        '\u{a0}'..='\u{24f}' => 0.8,
        '\u{370}'..='\u{52f}' => 0.85,
        '\u{1f000}'..='\u{1faff}' => 1.4,
        _ => 1.05,
    }
}

fn width(text: &str) -> f64 {
    text.chars().map(em).sum::<f64>() * SAFETY
}

/// Whether a line may end after this letter without a space.
fn breaks_after(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

fn pieces(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    for (at, c) in line.char_indices() {
        let end = at + c.len_utf8();
        if c == ' ' || breaks_after(c) {
            found.push(&line[start..end]);
            start = end;
        }
    }
    if start < line.len() {
        found.push(&line[start..]);
    }
    found
}

/// The places where the lines of a text begin when it is set `room` em wide.
fn line_starts(text: &str, room: f64) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut offset = 0;
    for line in text.split('\n') {
        starts.push(offset);
        let mut used = 0.0;
        let mut at = offset;
        for piece in pieces(line) {
            let whole = width(piece);
            if used > 0.0 && used + width(piece.trim_end()) > room {
                starts.push(at);
                used = 0.0;
            }
            if whole > room {
                for (inner, c) in piece.char_indices() {
                    let one = em(c) * SAFETY;
                    if used > 0.0 && used + one > room {
                        starts.push(at + inner);
                        used = 0.0;
                    }
                    used += one;
                }
            } else {
                used += whole;
            }
            at += piece.len();
        }
        offset += line.len() + 1;
    }
    starts
}

/// The height of one paragraph, its space above included.
pub(super) fn paragraph_height(text: &str, size: f64, width: f64) -> f64 {
    let lines = line_starts(text, (width / size).max(1.0)).len();
    lines as f64 * size * LINE_HEIGHT + size * PARAGRAPH_GAP
}

/// The start of a text that takes at most `height`, and the rest.
pub(super) fn cut(text: &str, size: f64, width: f64, height: f64) -> (&str, &str) {
    let lines = ((height - size * PARAGRAPH_GAP) / (size * LINE_HEIGHT) + 1e-6)
        .floor()
        .max(0.0) as usize;
    match line_starts(text, (width / size).max(1.0)).get(lines) {
        Some(&at) => (text[..at].trim_end(), text[at..].trim_start()),
        None => (text, ""),
    }
}

/// The largest of `sizes`, which go from large to small, at which every paragraph fits.
pub(super) fn largest(texts: &[String], sizes: &[u32], width: f64, height: f64) -> Option<u32> {
    sizes.iter().copied().find(|size| {
        let size = f64::from(*size);
        texts
            .iter()
            .map(|text| paragraph_height(text, size, width))
            .sum::<f64>()
            <= height
    })
}
