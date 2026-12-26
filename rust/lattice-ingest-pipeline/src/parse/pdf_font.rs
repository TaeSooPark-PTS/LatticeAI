use std::collections::BTreeMap;

use lopdf::{decode_text_string, dictionary, Dictionary, Document, Encoding, Object};

use super::pdf_cursor::Spacing;
use super::pdf_korean::KoreanCodes;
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

/// How the strings of a font become text.
pub enum Decoder<'a> {
    Library(Encoding<'a>),
    Korean(KoreanCodes),
    /// Glyph numbers that only the embedded font understands.
    Unreadable,
}

impl Decoder<'_> {
    pub fn decode(&self, bytes: &[u8]) -> Option<String> {
        match self {
            Self::Library(encoding) => Document::decode_text(encoding, bytes).ok(),
            Self::Korean(codes) => codes.decode(bytes),
            Self::Unreadable => None,
        }
    }
}

fn composite<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<&'a Dictionary> {
    if font.get(b"Subtype").ok()?.as_name().ok()? != b"Type0" {
        return None;
    }
    let descendant = resolved(doc, font, b"DescendantFonts")?
        .as_array()
        .ok()?
        .first()?;
    doc.dereference(descendant).ok()?.1.as_dict().ok()
}

fn korean_collection(doc: &Document, descendant: &Dictionary) -> bool {
    let ordering = || {
        let system = resolved(doc, descendant, b"CIDSystemInfo")?
            .as_dict()
            .ok()?;
        resolved(doc, system, b"Ordering")?.as_str().ok()
    };
    ordering() == Some(b"Korea1")
}

fn encoding_name<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<&'a [u8]> {
    resolved(doc, font, b"Encoding")?.as_name().ok()
}

fn is_identity(name: &[u8]) -> bool {
    matches!(name, b"Identity-H" | b"Identity-V")
}

fn has_unicode_map(doc: &Document, font: &Dictionary) -> bool {
    resolved(doc, font, b"ToUnicode").is_some_and(|map| map.as_stream().is_ok())
}

pub fn font_decoder<'a>(
    doc: &'a Document,
    font: &'a Dictionary,
    max_bytes: usize,
) -> Option<Decoder<'a>> {
    let name = encoding_name(doc, font);
    if !has_unicode_map(doc, font) {
        if let Some(codes) = name.and_then(KoreanCodes::named) {
            return Some(Decoder::Korean(codes));
        }
        if let Some(descendant) = composite(doc, font).filter(|_| name.is_some_and(is_identity)) {
            return Some(if korean_collection(doc, descendant) {
                Decoder::Korean(KoreanCodes::CID)
            } else {
                Decoder::Unreadable
            });
        }
    }
    let encoding = font.get_font_encoding_with_limit(doc, max_bytes).ok()?;
    if is_unresolved(doc, font, &encoding) {
        if let Some(mapped) = from_unicode_map(doc, font, max_bytes) {
            return Some(Decoder::Library(mapped));
        }
        if let Some(codes) = name.and_then(KoreanCodes::named) {
            return Some(Decoder::Korean(codes));
        }
    }
    Some(Decoder::Library(encoding))
}

/// Glyph widths of a font, as fractions of the font size.
#[derive(Debug, Clone)]
pub enum Widths {
    OneByte {
        first: usize,
        values: Vec<f32>,
        missing: f32,
    },
    Glyphs {
        codes: KoreanCodes,
        single: BTreeMap<u16, f32>,
        ranges: Vec<(u16, u16, f32)>,
        default: f32,
    },
}

fn float(doc: &Document, value: &Object) -> Option<f32> {
    doc.dereference(value)
        .ok()?
        .1
        .as_float()
        .ok()
        .filter(|value| value.is_finite())
}

fn glyph_number(doc: &Document, value: &Object) -> Option<u16> {
    u16::try_from(doc.dereference(value).ok()?.1.as_i64().ok()?).ok()
}

impl Widths {
    /// Reads the widths of a horizontal font, or `None` when the font does not state them.
    pub fn of(doc: &Document, font: &Dictionary) -> Option<Self> {
        match composite(doc, font) {
            Some(descendant) => Self::of_glyphs(doc, encoding_name(doc, font)?, descendant),
            None => Self::of_bytes(doc, font),
        }
    }

    fn of_bytes(doc: &Document, font: &Dictionary) -> Option<Self> {
        let scale = resolved(doc, font, b"FontMatrix")
            .and_then(|matrix| matrix.as_array().ok()?.first()?.as_float().ok())
            .unwrap_or(0.001);
        let first = resolved(doc, font, b"FirstChar")?.as_i64().ok()?;
        let values = resolved(doc, font, b"Widths")?
            .as_array()
            .ok()?
            .iter()
            .take(256)
            .map(|value| Some(float(doc, value)? * scale))
            .collect::<Option<_>>()?;
        let missing = resolved(doc, font, b"FontDescriptor")
            .and_then(|descriptor| resolved(doc, descriptor.as_dict().ok()?, b"MissingWidth"))
            .and_then(|width| width.as_float().ok())
            .unwrap_or(0.0);
        Some(Self::OneByte {
            first: usize::try_from(first).ok()?,
            values,
            missing: missing * scale,
        })
    }

    fn of_glyphs(doc: &Document, encoding: &[u8], font: &Dictionary) -> Option<Self> {
        if encoding.ends_with(b"V") {
            return None;
        }
        let codes = if is_identity(encoding) {
            KoreanCodes::CID
        } else {
            KoreanCodes::named(encoding)?
        };
        let default =
            resolved(doc, font, b"DW").map_or(Some(1000.0), |width| width.as_float().ok())?;
        let (mut single, mut ranges) = (BTreeMap::new(), Vec::new());
        let mut items = resolved(doc, font, b"W")
            .and_then(|widths| widths.as_array().ok())
            .into_iter()
            .flatten();
        while let (Some(first), Some(next)) = (items.next(), items.next()) {
            let first = glyph_number(doc, first)?;
            let next = doc.dereference(next).ok()?.1;
            if let Ok(list) = next.as_array() {
                for (glyph, width) in (first..=u16::MAX).zip(list) {
                    single.insert(glyph, float(doc, width)? / 1000.0);
                }
            } else {
                let last = glyph_number(doc, next)?;
                ranges.push((first, last, float(doc, items.next()?)? / 1000.0));
            }
        }
        ranges.sort_by_key(|range| range.0);
        Some(Self::Glyphs {
            codes,
            single,
            ranges,
            default: default / 1000.0,
        })
    }

    /// The width of every character of a string, and whether word spacing applies to it.
    fn each(&self, bytes: &[u8]) -> Vec<(f32, bool)> {
        match self {
            Self::OneByte {
                first,
                values,
                missing,
            } => bytes
                .iter()
                .map(|byte| {
                    let width = usize::from(*byte)
                        .checked_sub(*first)
                        .and_then(|index| values.get(index));
                    (width.copied().unwrap_or(*missing), *byte == b' ')
                })
                .collect(),
            Self::Glyphs {
                codes,
                single,
                ranges,
                default,
            } => codes
                .glyphs(bytes)
                .into_iter()
                .map(|glyph| {
                    let width = glyph.and_then(|glyph| {
                        single.get(&glyph).copied().or_else(|| {
                            let after = ranges.partition_point(|range| range.0 <= glyph);
                            let range = ranges.get(after.checked_sub(1)?)?;
                            (glyph <= range.1).then_some(range.2)
                        })
                    });
                    (width.unwrap_or(*default), false)
                })
                .collect(),
        }
    }

    /// How far the shown strings move the text position.
    pub fn advance(&self, operands: &[Object], spacing: &Spacing) -> f32 {
        operands
            .iter()
            .map(|operand| match operand {
                Object::String(bytes, _) => self
                    .each(bytes)
                    .into_iter()
                    .map(|(width, space)| {
                        let extra = if space { spacing.per_space } else { 0.0 };
                        (width * spacing.font_size + spacing.per_char + extra) * spacing.stretch
                    })
                    .sum(),
                Object::Array(items) => self.advance(items, spacing),
                Object::Integer(_) | Object::Real(_) => operand.as_float().map_or(0.0, |gap| {
                    -gap / 1000.0 * spacing.font_size * spacing.stretch
                }),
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
    /// Follows the span operators.
    pub fn operation(&mut self, operator: &str, operands: &[Object]) {
        match operator {
            "BMC" => self.0.push(Replacement::None),
            "BDC" => {
                let text = operands
                    .get(1)
                    .and_then(|properties| properties.as_dict().ok()?.get(b"ActualText").ok())
                    .and_then(|text| decode_text_string(text).ok());
                self.0
                    .push(text.map_or(Replacement::None, Replacement::Ready));
            }
            "EMC" => {
                self.0.pop();
            }
            _ => {}
        }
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
