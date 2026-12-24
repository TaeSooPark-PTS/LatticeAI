use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use lopdf::{content::Content, Dictionary, Document, Encoding, Object, ObjectId};

use super::pdf_font::{font_encoding, Spans, Widths};
use super::tables::pdf::PageGeometry;

pub const MAX_FORM_DEPTH: usize = 8;
/// Largest gap inside a word, as a fraction of the font size.
const MAX_TEXT_GAP: f32 = 0.15;

#[derive(Default)]
struct TextPosition {
    x: f32,
    y: f32,
    leading: f32,
}

#[derive(Default)]
pub struct VisualRow {
    pub y: f32,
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

type Encodings<'a> = BTreeMap<Vec<u8>, Encoding<'a>>;
type XObjects = BTreeMap<Vec<u8>, ObjectId>;

fn number(operands: &[Object], index: usize) -> f32 {
    operands
        .get(index)
        .and_then(|obj| obj.as_float().ok())
        .unwrap_or(0.0)
}

pub fn is_broken_glyph(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD | 0xFFFD
    ) || (ch.is_control() && !ch.is_whitespace())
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
                deref_dict(doc, value).and_then(|font| font_encoding(doc, font, max_bytes))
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

/// Widths by font name, with `None` for a font that was not remapped.
type FontWidths = BTreeMap<Vec<u8>, Option<Arc<Widths>>>;

fn collect_widths(
    doc: &Document,
    resources: &Dictionary,
    encodings: &Encodings<'_>,
    widths: &mut FontWidths,
) {
    let fonts = resources
        .get(b"Font")
        .ok()
        .and_then(|font| deref_dict(doc, font));
    for (name, value) in fonts.into_iter().flat_map(Dictionary::iter) {
        if widths.contains_key(name) {
            continue;
        }
        let found = encodings
            .get(name)
            .and_then(|encoding| Widths::of_remapped(doc, deref_dict(doc, value)?, encoding));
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
    fn encoding(&self, name: &[u8]) -> Option<&'s Encoding<'a>> {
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

pub struct Walker<'a> {
    doc: &'a Document,
    budget: usize,
    max_bytes: usize,
    visited: BTreeSet<ObjectId>,
    position: TextPosition,
    moved: bool,
    new_object: bool,
    scan: PageScan,
    geometry: Option<PageGeometry>,
    /// Widths of remapped fonts, for the page and every form being read.
    widths: Vec<FontWidths>,
    /// Where the last text ended, when the font's widths are known.
    text_end: Option<f32>,
    font_size: f32,
}

impl<'a> Walker<'a> {
    pub fn new(doc: &'a Document, budget: usize, max_bytes: usize) -> Self {
        Self {
            doc,
            budget,
            max_bytes,
            visited: BTreeSet::new(),
            position: TextPosition::default(),
            moved: true,
            new_object: false,
            scan: PageScan::default(),
            geometry: None,
            widths: Vec::new(),
            text_end: None,
            font_size: 1.0,
        }
    }

    /// Lets text of remapped fonts join across positioning steps that leave no gap.
    pub(super) fn use_page_widths(&mut self, page: ObjectId, encodings: &Encodings<'_>) {
        let doc = self.doc;
        let mut widths = FontWidths::new();
        if let Ok((direct, inherited)) = doc.get_page_resources(page) {
            let inherited = inherited
                .into_iter()
                .filter_map(|id| doc.get_dictionary(id).ok());
            for resources in direct.into_iter().chain(inherited) {
                collect_widths(doc, resources, encodings, &mut widths);
            }
        }
        self.widths.push(widths);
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
            row.cells.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        self.scan
    }

    fn decode(&mut self, operands: &[Object], encoding: &Encoding<'_>, output: &mut String) {
        for operand in operands {
            match operand {
                Object::String(bytes, _) => match Document::decode_text(encoding, bytes) {
                    Ok(text) if text.is_empty() && !bytes.is_empty() => {
                        self.scan.glyphs += bytes.len();
                        self.scan.broken_glyphs += bytes.len();
                    }
                    Ok(text) => {
                        for ch in text.chars().filter(|ch| !ch.is_whitespace()) {
                            self.scan.glyphs += 1;
                            if is_broken_glyph(ch) {
                                self.scan.broken_glyphs += 1;
                            }
                        }
                        output.push_str(&text);
                    }
                    Err(_) => {
                        self.scan.glyphs += bytes.len();
                        self.scan.broken_glyphs += bytes.len();
                    }
                },
                Object::Array(items) => {
                    for item in items {
                        if !matches!(item, Object::Array(_)) {
                            self.decode(std::slice::from_ref(item), encoding, output);
                        }
                    }
                }
                Object::Integer(gap) if *gap < -150 => output.push(' '),
                Object::Real(gap) if *gap < -150.0 => output.push(' '),
                _ => {}
            }
        }
    }

    fn place(&mut self, text: String, advance: Option<f32>) {
        let position = &self.position;
        let starts_row = match self.scan.rows.last() {
            None => true,
            Some(row) => (position.y - row.y).abs() > 2.0,
        } || (self.new_object && position.x == 0.0 && position.y == 0.0);
        if starts_row {
            self.scan.rows.push(VisualRow {
                y: position.y,
                cells: Vec::new(),
            });
        }
        let (x, moved) = (position.x, self.moved);
        let continues = !starts_row
            && advance.is_some()
            && self
                .text_end
                .is_some_and(|end| (x - end).abs() <= self.font_size * MAX_TEXT_GAP);
        let start = if moved { Some(x) } else { self.text_end };
        self.text_end = start.zip(advance).map(|(start, advance)| start + advance);
        if let Some(row) = self.scan.rows.last_mut() {
            match row
                .cells
                .last_mut()
                .filter(|(cell_x, _)| !moved || continues || (x - *cell_x).abs() < 12.0)
            {
                Some((_, previous)) => previous.push_str(&text),
                None => row.cells.push((x, text)),
            }
        }
        self.moved = false;
        self.new_object = false;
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
            collect_widths(doc, resources, &encodings, &mut widths);
        }
        self.widths.push(widths);
        let inner = Scope {
            encodings: &encodings,
            xobjects: &xobjects,
            parent: Some(scope),
        };
        self.moved = true;
        self.new_object = true;
        let saved = self
            .geometry
            .as_mut()
            .map(|geometry| geometry.enter_form(&stream.dict));
        if self.walk(&bytes, &inner, depth + 1).is_err() {
            self.scan.broken_forms += 1;
        }
        self.widths.pop();
        self.text_end = None;
        if let (Some(geometry), Some(saved)) = (self.geometry.as_mut(), saved) {
            geometry.leave_form(saved);
        }
        self.moved = true;
    }

    pub fn walk(
        &mut self,
        bytes: &[u8],
        scope: &Scope<'_, 'a>,
        depth: usize,
    ) -> Result<(), lopdf::Error> {
        let content = Content::decode(bytes)?;
        let mut encoding: Option<&Encoding<'a>> = None;
        let mut widths: Option<Arc<Widths>> = None;
        let mut spans = Spans::default();
        for operation in &content.operations {
            let operands = &operation.operands;
            let operator = operation.operator.as_str();
            if let Some(geometry) = self.geometry.as_mut() {
                geometry.operation(operator, operands);
            }
            let opens_blank = spans.operation(operator, operands);
            if let Some(geometry) = self.geometry.as_mut().filter(|_| opens_blank) {
                if widths.is_some() {
                    // WHY: tables drop text that is only a space, so it has to end the text before it.
                    geometry.show(" ", &[]);
                }
            }
            match operator {
                "BT" => {
                    self.position.x = 0.0;
                    self.position.y = 0.0;
                    self.moved = true;
                    self.new_object = true;
                }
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
                    self.font_size = number(operands, 1).abs();
                }
                "Tm" => {
                    self.position.x = number(operands, 4);
                    self.position.y = number(operands, 5);
                    self.moved = true;
                }
                "Td" | "TD" => {
                    self.position.x += number(operands, 0);
                    let dy = number(operands, 1);
                    self.position.y += dy;
                    if operator == "TD" {
                        self.position.leading = -dy;
                    }
                    self.moved = true;
                }
                "TL" => self.position.leading = number(operands, 0),
                "T*" | "'" | "\"" => {
                    self.position.y -= self.position.leading;
                    self.moved = true;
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
            let advance = widths
                .as_ref()
                .map(|widths| widths.advance(text_operands) * self.font_size);
            if let Some(replacement) = spans.replace(&text) {
                let readable = replacement.chars().filter(|ch| !ch.is_whitespace()).count();
                (self.scan.glyphs, self.scan.broken_glyphs) = (counted.0 + readable, counted.1);
                text = replacement;
            }
            if let Some(geometry) = self.geometry.as_mut() {
                geometry.show(&text, text_operands);
            }
            self.place(text, advance);
        }
        Ok(())
    }
}
