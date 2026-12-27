use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use flate2::{write::ZlibEncoder, Compression};
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::Metrics;
use skrifa::raw::tables::cmap::PlatformId;
use skrifa::raw::TableProvider;
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider};

use crate::Result;

const FONT_ID: Ref = Ref::new(3);
const FONT: Name<'static> = Name(b"F1");
const WIDTH: f32 = 499.0;

fn font_bytes() -> Option<Vec<u8>> {
    #[cfg(target_os = "windows")]
    let system = ["C:/Windows/Fonts/malgun.ttf", "C:/Windows/Fonts/msyh.ttc"];
    #[cfg(target_os = "macos")]
    let system = [
        "/Library/Fonts/NanumGothic.ttf",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let system = [
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ];
    std::env::var_os("LATTICEAI_PDF_FONT")
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain(system.map(std::path::PathBuf::from))
        .filter_map(|path| {
            let size = std::fs::metadata(&path).ok()?.len();
            (size <= 32 * 1024 * 1024)
                .then(|| std::fs::read(path).ok())
                .flatten()
        })
        .find(|bytes| bytes.starts_with(&[0, 1, 0, 0]) && FontRef::new(bytes).is_ok())
}

fn compressed(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

/// The glyph of a character. Some fonts spread their letters over several tables, so every table
/// of Unicode characters is asked, not only the best one.
fn glyph_of(font: &FontRef<'_>, c: char) -> Option<u16> {
    let letters = font.cmap().ok()?;
    (0..)
        .zip(letters.encoding_records())
        .filter(|(_, table)| {
            matches!(
                (table.platform_id(), table.encoding_id()),
                (PlatformId::Unicode, _) | (PlatformId::Windows, 1 | 10)
            )
        })
        .filter_map(|(index, _)| letters.subtable(index).ok())
        .find_map(|table| table.map_codepoint(c).filter(|id| *id != GlyphId::NOTDEF))
        .and_then(|id| u16::try_from(id.to_u32()).ok())
}

/// The first PostScript name of a font that is stored as Unicode text.
fn unicode_name(font: &FontRef<'_>) -> Option<String> {
    let names = font.name().ok()?;
    names
        .name_record()
        .iter()
        .filter(|name| name.name_id() == StringId::POSTSCRIPT_NAME && name.is_unicode())
        .find_map(|name| name.string(names.string_data()).ok())
        .map(|name| name.to_string())
}

struct EmbeddedFont<'a> {
    face: FontRef<'a>,
    metrics: Metrics,
    chars: BTreeMap<char, u16>,
}

impl EmbeddedFont<'_> {
    fn glyph(&self, c: char) -> u16 {
        glyph_of(&self.face, c).unwrap_or(0)
    }

    fn measure(&self, units: f32) -> f32 {
        units * 1000.0 / f32::from(self.metrics.units_per_em)
    }

    fn width(&self, c: char) -> f32 {
        let widths = self
            .face
            .glyph_metrics(Size::unscaled(), LocationRef::default());
        self.measure(widths.advance_width(self.glyph(c).into()).unwrap_or(0.0))
    }

    fn write(&self, pdf: &mut Pdf, bytes: &[u8]) -> Result<()> {
        let name = unicode_name(&self.face).unwrap_or_else(|| "LatticeUnicode".into());
        let name = Name(name.as_bytes());
        let descendant = Ref::new(4);
        let descriptor = Ref::new(5);
        let program = Ref::new(6);
        let unicode = Ref::new(7);
        let glyph_map = Ref::new(8);
        let info = || SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"Identity"),
            supplement: 0,
        };
        pdf.type0_font(FONT_ID)
            .base_font(name)
            .encoding_predefined(Name(b"Identity-H"))
            .descendant_font(descendant)
            .to_unicode(unicode);
        let mut cid = pdf.cid_font(descendant);
        cid.subtype(CidFontType::Type2)
            .base_font(name)
            .system_info(info())
            .font_descriptor(descriptor)
            .cid_to_gid_map_stream(glyph_map);
        cid.widths()
            .consecutive(1, self.chars.keys().map(|&c| self.width(c)));
        cid.finish();
        let bb = self.metrics.bounds.unwrap_or_default();
        pdf.font_descriptor(descriptor)
            .name(name)
            .flags(FontFlags::SYMBOLIC)
            .bbox(Rect::new(
                self.measure(bb.x_min),
                self.measure(bb.y_min),
                self.measure(bb.x_max),
                self.measure(bb.y_max),
            ))
            .italic_angle(self.metrics.italic_angle)
            .ascent(self.measure(self.metrics.ascent))
            .descent(self.measure(self.metrics.descent))
            .cap_height(self.measure(self.metrics.cap_height.unwrap_or(self.metrics.ascent)))
            .stem_v(80.0)
            .font_file2(program);
        let data = compressed(bytes)?;
        let mut font_stream = pdf.stream(program, &data);
        font_stream.filter(Filter::FlateDecode);
        font_stream.pair(Name(b"Length1"), bytes.len() as i32);
        font_stream.finish();
        let mut cmap = UnicodeCmap::new(Name(b"LatticeUnicode"), info());
        let mut map = vec![0, 0];
        for (&c, &id) in &self.chars {
            cmap.pair(id, c);
            map.extend(self.glyph(c).to_be_bytes());
        }
        pdf.stream(unicode, cmap.finish().as_slice());
        pdf.stream(glyph_map, &map);
        Ok(())
    }
}

fn helvetica_width(c: char) -> f32 {
    match c {
        ' ' | 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|' => 278.0,
        'm' | 'w' | 'M' | '#' | '%' | '&' | '@' => 890.0,
        'W' => 950.0,
        'A'..='Z' => 730.0,
        _ => 570.0,
    }
}

fn wrap(text: &str, size: f32, width: impl Fn(char) -> f32) -> Vec<String> {
    let mut output = Vec::new();
    for raw in text.split('\n') {
        let mut line = String::new();
        let mut used = 0.0;
        for word in raw.split_whitespace() {
            let word_width = word.chars().map(&width).sum::<f32>() * size / 1000.0;
            let space = width(' ') * size / 1000.0;
            if !line.is_empty() {
                if used + space + word_width > WIDTH {
                    output.push(std::mem::take(&mut line));
                    used = 0.0;
                } else {
                    line.push(' ');
                    used += space;
                }
            }
            for c in word.chars() {
                let next = width(c) * size / 1000.0;
                if !line.is_empty() && used + next > WIDTH {
                    output.push(std::mem::take(&mut line));
                    used = 0.0;
                }
                line.push(c);
                used += next;
            }
        }
        output.push(line);
    }
    output
}

pub fn render_pdf(title: &str, body: &str) -> Result<Vec<u8>> {
    let bytes = (!title.is_ascii() || !body.is_ascii())
        .then(font_bytes)
        .flatten();
    render(title, body, bytes.as_deref())
}

fn render(title: &str, body: &str, font_bytes: Option<&[u8]>) -> Result<Vec<u8>> {
    let font = font_bytes
        .and_then(|bytes| FontRef::new(bytes).ok())
        .map(|face| {
            let chars = title
                .chars()
                .chain(body.chars())
                .chain([' '])
                .filter(|c| !c.is_control())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .take(u16::MAX as usize)
                .enumerate()
                .map(|(index, c)| (c, (index + 1) as u16))
                .collect();
            let metrics = face.metrics(Size::unscaled(), LocationRef::default());
            EmbeddedFont {
                face,
                metrics,
                chars,
            }
        });
    let width = |c| {
        font.as_ref()
            .map_or_else(|| helvetica_width(c), |font| font.width(c))
    };
    let mut lines = Vec::new();
    if !title.trim().is_empty() {
        lines.extend(
            wrap(title, 22.0, width)
                .into_iter()
                .map(|line| (line, 22.0, 28.0)),
        );
        lines.push((String::new(), 11.0, 16.0));
    }
    lines.extend(
        wrap(body, 11.0, width)
            .into_iter()
            .map(|line| (line, 11.0, 15.0)),
    );
    let mut pdf = Pdf::new();
    let root = Ref::new(2);
    let info = Ref::new(9);
    pdf.catalog(Ref::new(1)).pages(root);
    pdf.document_info(info).title(TextStr(title));
    if let (Some(font), Some(bytes)) = (&font, font_bytes) {
        font.write(&mut pdf, bytes)?;
    } else {
        pdf.type1_font(FONT_ID).base_font(Name(b"Helvetica"));
    }
    let mut pages = Vec::new();
    let mut lines = lines.into_iter().peekable();
    while lines.peek().is_some() {
        let id = Ref::new(10 + 2 * pages.len() as i32);
        let stream = Ref::new(id.get() + 1);
        pages.push(id);
        let mut page = pdf.page(id);
        page.media_box(Rect::new(0.0, 0.0, 595.0, 842.0))
            .parent(root)
            .contents(stream);
        page.resources().fonts().pair(FONT, FONT_ID);
        page.finish();
        let mut content = Content::new();
        content.begin_text().next_line(48.0, 786.0);
        let mut y = 786.0;
        while let Some((line, size, advance)) = lines.next_if(|(_, size, _)| y - size >= 48.0) {
            let encoded: Vec<u8> = if let Some(font) = &font {
                line.chars()
                    .flat_map(|c| {
                        font.chars
                            .get(&c)
                            .copied()
                            .unwrap_or_default()
                            .to_be_bytes()
                    })
                    .collect()
            } else {
                line.chars()
                    .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
                    .collect()
            };
            content
                .set_font(FONT, size)
                .show(Str(&encoded))
                .next_line(0.0, -advance);
            y -= advance;
        }
        content.end_text();
        pdf.stream(stream, &compressed(&content.finish())?)
            .filter(Filter::FlateDecode);
    }
    pdf.pages(root)
        .kids(pages.iter().copied())
        .count(pages.len() as i32);
    Ok(pdf.finish())
}
