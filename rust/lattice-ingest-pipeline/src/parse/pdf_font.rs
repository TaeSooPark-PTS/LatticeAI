use std::collections::BTreeMap;

use lopdf::{decode_text_string, dictionary, Dictionary, Document, Encoding, Object};

use super::pdf_walk::is_broken_glyph;

const REPLACEMENT: u16 = 0xFFFD;

fn resolved<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    doc.dereference(dict.get(key).ok()?)
        .ok()
        .map(|(_, value)| value)
}

fn differences<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<&'a [Object]> {
    let encoding = resolved(doc, font, b"Encoding")?.as_dict().ok()?;
    let names = resolved(doc, encoding, b"Differences")?.as_array().ok()?;
    Some(names)
}

/// Whether the library gave up on the font's own encoding, although `ToUnicode` may describe it.
///
/// It reads a whole font as `StandardEncoding` when one glyph name in `Differences` is not a
/// known one, and cannot decode a named encoding it does not have.
fn is_unresolved(doc: &Document, font: &Dictionary, encoding: &Encoding<'_>) -> bool {
    match encoding {
        Encoding::OneByteEncoding(_) => differences(doc, font).is_some(),
        Encoding::SimpleEncoding(_) => encoding.bytes_to_string(b"  ").is_err(),
        _ => false,
    }
}

fn known_glyph(name: &[u8]) -> Option<Vec<u16>> {
    let font = dictionary! {
        "Type" => "Font",
        "Encoding" => dictionary! {
            "Differences" => vec![0.into(), Object::Name(name.to_vec())],
        },
    };
    let doc = Document::new();
    let encoding = font.get_font_encoding(&doc).ok()?;
    matches!(encoding, Encoding::Differences(_))
        .then(|| encoding.bytes_to_string(&[0]).ok())
        .flatten()
        .map(|text| text.encode_utf16().collect())
}

fn glyph_names(names: &[Object]) -> BTreeMap<u32, &[u8]> {
    let mut output = BTreeMap::new();
    let mut code = 0u32;
    for item in names {
        match item {
            Object::Integer(next) => code = u32::try_from(*next).unwrap_or(u32::MAX),
            Object::Name(name) => {
                output.insert(code, name.as_slice());
                code = code.saturating_add(1);
            }
            _ => {}
        }
    }
    output
}

/// Reads the font through `ToUnicode`, which the PDF standard ranks above glyph names.
fn from_unicode_map(
    doc: &Document,
    font: &Dictionary,
    max_bytes: usize,
) -> Option<Encoding<'static>> {
    let map_only = dictionary! {
        "Type" => "Font",
        "ToUnicode" => font.get(b"ToUnicode").ok()?.clone(),
    };
    let encoding = map_only.get_font_encoding_with_limit(doc, max_bytes).ok()?;
    let Encoding::UnicodeMapEncoding(mut map) = encoding else {
        return None;
    };
    if let Some(names) = differences(doc, font) {
        if map.bf_ranges[0].is_empty() {
            return None;
        }
        let names = glyph_names(names);
        for code in 0..=255 {
            if map.get(code, 1).is_none() {
                let text = names.get(&code).and_then(|name| known_glyph(name));
                map.put_char(code, 1, text.unwrap_or_else(|| vec![REPLACEMENT]));
            }
        }
    } else if map.bf_ranges.iter().all(|ranges| ranges.is_empty()) {
        return None;
    }
    Some(Encoding::UnicodeMapEncoding(map))
}

pub fn font_encoding<'a>(
    doc: &'a Document,
    font: &'a Dictionary,
    max_bytes: usize,
) -> Option<Encoding<'a>> {
    let encoding = font.get_font_encoding_with_limit(doc, max_bytes).ok()?;
    if is_unresolved(doc, font, &encoding) {
        if let Some(mapped) = from_unicode_map(doc, font, max_bytes) {
            return Some(mapped);
        }
    }
    Some(encoding)
}

/// Glyph widths of a one-byte font, as fractions of the font size.
#[derive(Debug, Clone)]
pub struct Widths {
    first: usize,
    values: Vec<f32>,
}

impl Widths {
    /// Widths of a font that [`font_encoding`] had to read through `ToUnicode`.
    ///
    /// Other fonts keep the established spacing rules, so their text does not change.
    pub fn of_remapped(doc: &Document, font: &Dictionary, encoding: &Encoding<'_>) -> Option<Self> {
        differences(doc, font).filter(|_| matches!(encoding, Encoding::UnicodeMapEncoding(_)))?;
        let scale = resolved(doc, font, b"FontMatrix")
            .and_then(|matrix| matrix.as_array().ok()?.first()?.as_float().ok())
            .unwrap_or(0.001);
        let first = resolved(doc, font, b"FirstChar")?.as_i64().ok()?;
        let values = resolved(doc, font, b"Widths")?
            .as_array()
            .ok()?
            .iter()
            .take(256)
            .map(|value| {
                let width = doc.dereference(value).ok()?.1.as_float().ok()?;
                Some(width * scale)
            })
            .collect::<Option<_>>()?;
        Some(Self {
            first: usize::try_from(first).ok()?,
            values,
        })
    }

    /// How far the shown strings move the text position, as a fraction of the font size.
    pub fn advance(&self, operands: &[Object]) -> f32 {
        operands
            .iter()
            .map(|operand| match operand {
                Object::String(bytes, _) => bytes
                    .iter()
                    .filter_map(|byte| self.values.get(usize::from(*byte).checked_sub(self.first)?))
                    .sum(),
                Object::Array(items) => self.advance(items),
                Object::Integer(_) | Object::Real(_) => {
                    operand.as_float().map_or(0.0, |gap| -gap / 1000.0)
                }
                _ => 0.0,
            })
            .sum()
    }
}

#[derive(Default)]
enum Replacement {
    #[default]
    None,
    Ready(String),
    /// The span started with readable text, so the replacement is not needed.
    Unneeded,
    Used,
}

/// Marked-content spans of one content stream that carry their own text.
///
/// `ActualText` stands in only for glyphs that cannot be read, such as the space that Chrome
/// maps to a control character. Readable text is left as it is.
#[derive(Default)]
pub struct Spans(Vec<Replacement>);

impl Spans {
    /// Follows the span operators, and tells whether one opened that stands for a space.
    pub fn operation(&mut self, operator: &str, operands: &[Object]) -> bool {
        match operator {
            "BMC" => self.0.push(Replacement::None),
            "BDC" => {
                let text = operands
                    .get(1)
                    .and_then(|properties| properties.as_dict().ok()?.get(b"ActualText").ok())
                    .and_then(|text| decode_text_string(text).ok());
                let blank = text.as_deref().is_some_and(|text| text == " ");
                self.0
                    .push(text.map_or(Replacement::None, Replacement::Ready));
                return blank;
            }
            "EMC" => {
                self.0.pop();
            }
            _ => {}
        }
        false
    }

    /// The text to use instead of `shown`, or `None` to keep it.
    pub fn replace(&mut self, shown: &str) -> Option<String> {
        let span = self.0.last_mut()?;
        match std::mem::take(span) {
            Replacement::Ready(text) if shown.chars().any(is_broken_glyph) => {
                *span = Replacement::Used;
                Some(text)
            }
            Replacement::Ready(_) => {
                *span = Replacement::Unneeded;
                None
            }
            Replacement::Used => {
                *span = Replacement::Used;
                Some(String::new())
            }
            kept => {
                *span = kept;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
