use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use lopdf::{content::Content, Dictionary, Document, Object, ObjectId};

use super::pdf_cursor::{Matrix, Placement, TextCursor};
use super::pdf_font::{font_decoder, Decoder, Spans, Widths};
use super::tables::pdf::PageGeometry;

pub const MAX_FORM_DEPTH: usize = 8;
/// Largest gap inside a word, as a fraction of the font size.
const MAX_LETTER_GAP: f32 = 0.15;
/// Largest gap between two words of a sentence. A wider one separates columns.
const MAX_WORD_GAP: f32 = 0.8;
/// How far text may step back, as kerning does, and still continue the word.
const MAX_STEP_BACK: f32 = 0.5;
/// How far apart two baselines of one line may be, in points.
const SAME_LINE: f32 = 2.0;
/// Distance from the start of a cell that still belongs to it when the font has no widths.
const UNKNOWN_WIDTH_REACH: f32 = 12.0;

#[derive(Default)]
pub struct VisualRow {
    pub cells: Vec<(f32, String)>,
}

#[derive(Default)]
pub struct PageScan {
    pub rows: Vec<VisualRow>,
    pub glyphs: usize,
    pub broken_glyphs: usize,
    pub images: usize,
    pub forms: usize,
    pub broken_forms: usize,
}

type Encodings<'a> = BTreeMap<Vec<u8>, Decoder<'a>>;
type XObjects = BTreeMap<Vec<u8>, ObjectId>;

pub fn is_broken_glyph(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD | 0xFFFD
    ) || (ch.is_control() && !ch.is_whitespace())
}

/// Spells out joined letters, and reads the tab that some fonts map their space to.
fn plain(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{FB00}' => output.push_str("ff"),
            '\u{FB01}' => output.push_str("fi"),
            '\u{FB02}' => output.push_str("fl"),
            '\u{FB03}' => output.push_str("ffi"),
            '\u{FB04}' => output.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => output.push_str("st"),
            '\t' | '\u{A0}' => output.push(' '),
            _ => output.push(ch),
        }
    }
    output
}

fn deref_dict<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    doc.dereference(object)
        .ok()
        .and_then(|(_, object)| object.as_dict().ok())
}

fn collect<'a>(
    doc: &'a Document,
    resources: &'a Dictionary,
    max_bytes: usize,
    encodings: &mut Encodings<'a>,
    xobjects: &mut XObjects,
) {
    if let Some(fonts) = resources
        .get(b"Font")
        .ok()
        .and_then(|font| deref_dict(doc, font))
    {
        for (name, value) in fonts.iter() {
            if encodings.contains_key(name) {
                continue;
            }
            if let Some(encoding) =
                deref_dict(doc, value).and_then(|font| font_decoder(doc, font, max_bytes))
            {
                encodings.insert(name.clone(), encoding);
            }
        }
    }
    if let Some(objects) = resources
        .get(b"XObject")
        .ok()
        .and_then(|value| deref_dict(doc, value))
    {
        for (name, value) in objects.iter() {
            if let Object::Reference(id) = value {
                xobjects.entry(name.clone()).or_insert(*id);
            }
        }
    }
}

/// Widths by font name, with `None` for a font that does not state them.
type FontWidths = BTreeMap<Vec<u8>, Option<Arc<Widths>>>;

fn collect_widths(doc: &Document, resources: &Dictionary, widths: &mut FontWidths) {
    let fonts = resources
        .get(b"Font")
        .ok()
        .and_then(|font| deref_dict(doc, font));
    for (name, value) in fonts.into_iter().flat_map(Dictionary::iter) {
        if widths.contains_key(name) {
            continue;
        }
        let found = deref_dict(doc, value).and_then(|font| Widths::of(doc, font));
        widths.insert(name.clone(), found.map(Arc::new));
    }
}

pub fn page_resources(
    doc: &Document,
    page: ObjectId,
    max_bytes: usize,
) -> Result<(Encodings<'_>, XObjects), lopdf::Error> {
    let mut encodings = BTreeMap::new();
    let mut xobjects = BTreeMap::new();
    let (direct, inherited) = doc.get_page_resources(page)?;
    if let Some(resources) = direct {
        collect(doc, resources, max_bytes, &mut encodings, &mut xobjects);
    }
    for id in inherited {
        if let Ok(resources) = doc.get_dictionary(id) {
            collect(doc, resources, max_bytes, &mut encodings, &mut xobjects);
        }
    }
    Ok((encodings, xobjects))
}

pub struct Scope<'s, 'a> {
    pub encodings: &'s Encodings<'a>,
    pub xobjects: &'s XObjects,
    pub parent: Option<&'s Scope<'s, 'a>>,
}

impl<'s, 'a> Scope<'s, 'a> {
    fn encoding(&self, name: &[u8]) -> Option<&'s Decoder<'a>> {
        self.encodings
            .get(name)
            .or_else(|| self.parent.and_then(|parent| parent.encoding(name)))
    }

    fn xobject(&self, name: &[u8]) -> Option<ObjectId> {
        self.xobjects
            .get(name)
            .copied()
            .or_else(|| self.parent.and_then(|parent| parent.xobject(name)))
    }
}

/// The baseline and the end of the text read last.
struct LastText {
    placement: Placement,
    end: Option<(f32, f32)>,
}

pub struct Walker<'a> {
    doc: &'a Document,
    budget: usize,
    max_bytes: usize,
    visited: BTreeSet<ObjectId>,
    cursor: TextCursor,
    scan: PageScan,
    geometry: Option<PageGeometry>,
    /// Widths of the fonts of the page and of every form being read.
    widths: Vec<FontWidths>,
    last: Option<LastText>,
    /// Whether the string being read ends with a space that no glyph drew.
    guessed_space: bool,
    /// The same for the text placed last.
    ended_guessed: bool,
}

impl<'a> Walker<'a> {
    pub fn new(
        doc: &'a Document,
        page: ObjectId,
        frame: Matrix,
        budget: usize,
        max_bytes: usize,
    ) -> Self {
        let mut widths = FontWidths::new();
        if let Ok((direct, inherited)) = doc.get_page_resources(page) {
            let inherited = inherited
                .into_iter()
                .filter_map(|id| doc.get_dictionary(id).ok());
            for resources in direct.into_iter().chain(inherited) {
                collect_widths(doc, resources, &mut widths);
            }
        }
        Self {
            doc,
            budget,
            max_bytes,
            visited: BTreeSet::new(),
            cursor: TextCursor::new(frame),
            scan: PageScan::default(),
            geometry: None,
            widths: vec![widths],
            last: None,
            guessed_space: false,
            ended_guessed: false,
        }
    }

    pub(super) fn record_geometry(&mut self, geometry: PageGeometry) {
        self.geometry = Some(geometry);
    }

    pub(super) fn take_geometry(&mut self) -> Option<PageGeometry> {
        self.geometry.take()
    }

    pub fn remaining(&self) -> usize {
        self.budget
    }

    pub fn finish(mut self) -> PageScan {
        for row in &mut self.scan.rows {
            row.cells.retain(|(_, text)| !text.trim().is_empty());
            row.cells.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        self.scan
    }

    fn decode(&mut self, operands: &[Object], decoder: &Decoder<'_>, output: &mut String) {
        for operand in operands {
            match operand {
                Object::String(bytes, _) => match decoder.decode(bytes) {
                    Some(text) if !text.is_empty() || bytes.is_empty() => {
                        let text = plain(&text);
                        for ch in text.chars().filter(|ch| !ch.is_whitespace()) {
                            self.scan.glyphs += 1;
                            if is_broken_glyph(ch) {
                                self.scan.broken_glyphs += 1;
                            }
                        }
                        self.append(output, &text);
                    }
                    _ => {
                        self.scan.glyphs += bytes.len();
                        self.scan.broken_glyphs += bytes.len();
                    }
                },
                Object::Array(items) => {
                    for item in items {
                        if !matches!(item, Object::Array(_)) {
                            self.decode(std::slice::from_ref(item), decoder, output);
                        }
                    }
                }
                Object::Integer(_) | Object::Real(_) => {
                    let gap = operand.as_float().unwrap_or(0.0) / -1000.0;
                    if gap > MAX_LETTER_GAP && !output.ends_with(char::is_whitespace) {
                        output.push(' ');
                        self.guessed_space = true;
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds text, and drops a guessed space before it when a real one follows.
    fn append(&mut self, output: &mut String, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.guessed_space && output.ends_with(' ') && text.starts_with(char::is_whitespace) {
            output.pop();
        }
        self.guessed_space = false;
        output.push_str(text);
    }

    fn place(&mut self, text: String, at: Placement, end: Option<(f32, f32)>) {
        let after_guess = std::mem::replace(
            &mut self.ended_guessed,
            std::mem::take(&mut self.guessed_space),
        );
        let (x, height) = at.along((at.x, at.y));
        let last = self.last.replace(LastText { placement: at, end });
        let same_line = last.as_ref().is_some_and(|last| {
            let turned = last.placement.direction.0 * at.direction.0
                + last.placement.direction.1 * at.direction.1;
            let before = at.along((last.placement.x, last.placement.y)).1;
            turned > 0.9 && (height - before).abs() <= SAME_LINE
        });
        if !same_line || self.scan.rows.is_empty() {
            self.scan.rows.push(VisualRow::default());
        }
        let gap = last
            .and_then(|last| last.end)
            .filter(|_| at.size > 0.0)
            .map(|end| (x - at.along(end).0) / at.size);
        let Some(row) = self.scan.rows.last_mut() else {
            return;
        };
        let Some((start, cell)) = row.cells.last_mut() else {
            row.cells.push((x, text));
            return;
        };
        let continues = !at.moved
            || match gap {
                Some(gap) => (-MAX_STEP_BACK..=MAX_WORD_GAP).contains(&gap),
                None => (x - *start).abs() < UNKNOWN_WIDTH_REACH,
            };
        if !continues {
            row.cells.push((x, text));
            return;
        }
        if cell.trim().is_empty() {
            *start = x;
        }
        let spaced = at.moved && gap.is_some_and(|gap| gap > MAX_LETTER_GAP);
        let mut joined = std::mem::take(cell);
        if spaced
            && !joined.ends_with(char::is_whitespace)
            && !text.starts_with(char::is_whitespace)
        {
            joined.push(' ');
        }
        if after_guess && text.starts_with(char::is_whitespace) && joined.ends_with(' ') {
            joined.pop();
        }
        joined.push_str(&text);
        if let Some((_, cell)) = row.cells.last_mut() {
            *cell = joined;
        }
    }

    fn enter_form(&mut self, id: ObjectId, scope: &Scope<'_, 'a>, depth: usize) {
        if depth >= MAX_FORM_DEPTH || !self.visited.insert(id) {
            return;
        }
        let doc = self.doc;
        let Some(stream) = doc
            .get_object(id)
            .ok()
            .and_then(|object| object.as_stream().ok())
        else {
            return;
        };
        let subtype = stream
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|value| value.as_name().ok());
        match subtype {
            Some(b"Image") => {
                self.scan.images += 1;
                return;
            }
            Some(b"Form") => {}
            _ => return,
        }
        let Ok(bytes) = stream.decompressed_content_with_limit(self.budget) else {
            return;
        };
        self.budget = self.budget.saturating_sub(bytes.len());
        self.scan.forms += 1;
        let mut encodings = BTreeMap::new();
        let mut xobjects = BTreeMap::new();
        let mut widths = FontWidths::new();
        if let Some(resources) = stream
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|value| deref_dict(doc, value))
        {
            collect(
                doc,
                resources,
                self.max_bytes,
                &mut encodings,
                &mut xobjects,
            );
            collect_widths(doc, resources, &mut widths);
        }
        self.widths.push(widths);
        let inner = Scope {
            encodings: &encodings,
            xobjects: &xobjects,
            parent: Some(scope),
        };
        let saved = self.cursor.enter_form(&stream.dict);
        if self.walk(&bytes, &inner, depth + 1).is_err() {
            self.scan.broken_forms += 1;
        }
        self.widths.pop();
        self.cursor.leave_form(saved);
        if let Some(geometry) = self.geometry.as_mut() {
            geometry.leave_form();
        }
    }

    pub fn walk(
        &mut self,
        bytes: &[u8],
        scope: &Scope<'_, 'a>,
        depth: usize,
    ) -> Result<(), lopdf::Error> {
        let content = Content::decode(bytes)?;
        let mut encoding: Option<&Decoder<'a>> = None;
        let mut widths: Option<Arc<Widths>> = None;
        let mut spans = Spans::default();
        for operation in &content.operations {
            let operands = &operation.operands;
            let operator = operation.operator.as_str();
            self.cursor.operation(operator, operands);
            if let Some(geometry) = self.geometry.as_mut() {
                geometry.operation(operator, operands, self.cursor.ctm());
            }
            spans.operation(operator, operands);
            match operator {
                "Tf" => {
                    let name = operands.first().and_then(|value| value.as_name().ok());
                    encoding = name.and_then(|name| scope.encoding(name));
                    widths = name.and_then(|name| {
                        self.widths
                            .iter()
                            .rev()
                            .find_map(|fonts| fonts.get(name))
                            .cloned()
                            .flatten()
                    });
                }
                "Do" => {
                    if let Some(id) = operands
                        .first()
                        .and_then(|value| value.as_name().ok())
                        .and_then(|name| scope.xobject(name))
                    {
                        self.enter_form(id, scope, depth);
                    }
                    continue;
                }
                "BI" => {
                    self.scan.images += 1;
                    continue;
                }
                _ => {}
            }
            if !matches!(operator, "Tj" | "TJ" | "'" | "\"") {
                continue;
            }
            let Some(active) = encoding else { continue };
            let mut text = String::new();
            let text_operands = if operator == "\"" {
                operands.get(2..).unwrap_or_default()
            } else {
                operands
            };
            let counted = (self.scan.glyphs, self.scan.broken_glyphs);
            self.decode(text_operands, active, &mut text);
            if let Some(replacement) = spans.replace(&text) {
                let readable = replacement.chars().filter(|ch| !ch.is_whitespace()).count();
                (self.scan.glyphs, self.scan.broken_glyphs) = (counted.0 + readable, counted.1);
                text = replacement;
            }
            let at = self.cursor.place();
            let spacing = self.cursor.spacing();
            let end = widths
                .as_ref()
                .map(|widths| widths.advance(text_operands, &spacing))
                .filter(|advance| advance.is_finite())
                .map(|advance| self.cursor.advance(advance));
            if let Some(geometry) = self.geometry.as_mut() {
                let width = end.map(|end| at.along(end).0 - at.along((at.x, at.y)).0);
                geometry.show(&text, text_operands, &at, width);
            }
            self.place(text, at, end);
        }
        Ok(())
    }
}
