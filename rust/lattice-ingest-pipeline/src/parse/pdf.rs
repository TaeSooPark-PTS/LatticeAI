use lopdf::{Document, LoadOptions};
use serde::Serialize;

use super::pdf_walk::{page_resources, Scope, VisualRow, Walker};
use super::tables::pdf::{page_frame, PageGeometry};
use super::tables::TableSink;
use super::ParseError;

pub const BROKEN_GLYPH_LIMIT: f64 = 0.3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfLayer {
    Text,
    Scanned,
    Mixed,
    Empty,
}

impl PdfLayer {
    pub fn as_str(self) -> &'static str {
        match self {
            PdfLayer::Text => "text",
            PdfLayer::Scanned => "scanned",
            PdfLayer::Mixed => "mixed",
            PdfLayer::Empty => "empty",
        }
    }

    pub fn needs_ocr(self) -> bool {
        matches!(self, PdfLayer::Scanned | PdfLayer::Empty)
    }
}

pub const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PAGES: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PdfPage {
    pub page: u32,
    pub chars: usize,
    pub text: String,
    pub glyphs: usize,
    pub broken_glyphs: usize,
    pub images: usize,
    pub forms: usize,
    pub layer: PdfLayer,
}

impl PdfPage {
    pub fn broken_glyph_ratio(&self) -> f64 {
        if self.glyphs == 0 {
            0.0
        } else {
            self.broken_glyphs as f64 / self.glyphs as f64
        }
    }
}

pub fn classify_page(glyphs: usize, broken_glyphs: usize, images: usize) -> PdfLayer {
    let readable = glyphs.saturating_sub(broken_glyphs);
    let garbled = glyphs > 0 && broken_glyphs as f64 / glyphs as f64 > BROKEN_GLYPH_LIMIT;
    match (readable > 0 && !garbled, images > 0) {
        (true, false) => PdfLayer::Text,
        (true, true) => PdfLayer::Mixed,
        (false, _) if images > 0 || glyphs > 0 => PdfLayer::Scanned,
        (false, _) => PdfLayer::Empty,
    }
}

pub fn classify_document(pages: &[PdfPage]) -> PdfLayer {
    if pages.is_empty() {
        return PdfLayer::Empty;
    }
    let first = pages[0].layer;
    if pages.iter().all(|page| page.layer == first) {
        return first;
    }
    if pages
        .iter()
        .all(|page| matches!(page.layer, PdfLayer::Scanned | PdfLayer::Empty))
    {
        PdfLayer::Scanned
    } else {
        PdfLayer::Mixed
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PdfTable {
    pub page: u32,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseOutcome {
    pub text: String,
    pub pages: Vec<PdfPage>,
    pub tables: Vec<PdfTable>,
    pub needs_ocr_fallback: bool,
    pub layer: PdfLayer,
}

impl ParseOutcome {
    pub fn unreadable() -> Self {
        Self {
            text: String::new(),
            pages: Vec::new(),
            tables: Vec::new(),
            needs_ocr_fallback: true,
            layer: PdfLayer::Empty,
        }
    }
}

fn tables(page: u32, rows: &[VisualRow]) -> Vec<PdfTable> {
    let mut output = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let header = &rows[start].cells;
        let mut end = start + 1;
        if header.len() > 1 {
            while let Some(next) = rows.get(end).map(|row| &row.cells) {
                if next.len() != header.len()
                    || header
                        .iter()
                        .zip(next)
                        .any(|(a, b)| (a.0 - b.0).abs() > 8.0)
                {
                    break;
                }
                end += 1;
            }
            if end - start > 1 {
                output.push(PdfTable {
                    page,
                    rows: rows[start..end]
                        .iter()
                        .map(|row| {
                            row.cells
                                .iter()
                                .map(|(_, cell)| cell.trim().to_owned())
                                .collect()
                        })
                        .collect(),
                });
            }
        }
        start = end;
    }
    output
}

pub fn parse(bytes: &[u8]) -> Result<ParseOutcome, ParseError> {
    parse_with_tables(bytes, None)
}

pub(super) fn parse_with_tables(
    bytes: &[u8],
    mut sink: Option<&mut TableSink>,
) -> Result<ParseOutcome, ParseError> {
    if bytes.len() > MAX_BYTES {
        return Err(ParseError::Limit);
    }
    let doc = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            max_decompressed_size: Some(MAX_BYTES),
            ..LoadOptions::default()
        },
    )
    .map_err(pdf_error)?;
    let mut page_ids = doc.page_iter().take(MAX_PAGES + 1).collect::<Vec<_>>();
    if page_ids.len() > MAX_PAGES {
        return Err(ParseError::Limit);
    }
    let mut pages = Vec::with_capacity(page_ids.len());
    let mut grids = Vec::new();
    let mut remaining = MAX_BYTES;
    for (index, id) in page_ids.drain(..).enumerate() {
        let page = (index + 1) as u32;
        let content = doc
            .get_page_content_with_limit(id, remaining)
            .map_err(pdf_error)?;
        remaining = remaining
            .checked_sub(content.len())
            .ok_or(ParseError::Limit)?;
        let (encodings, xobjects) = page_resources(&doc, id, MAX_BYTES).map_err(pdf_error)?;
        let scope = Scope {
            encodings: &encodings,
            xobjects: &xobjects,
            parent: None,
        };
        let mut walker = Walker::new(&doc, remaining, MAX_BYTES);
        walker.use_page_widths(id, &encodings);
        if sink.is_some() {
            walker.record_geometry(PageGeometry::new(page_frame(&doc, id)));
        }
        walker.walk(&content, &scope, 0).map_err(pdf_error)?;
        if let (Some(sink), Some(geometry)) = (sink.as_deref_mut(), walker.take_geometry()) {
            geometry.collect(page, sink);
        }
        remaining = walker.remaining();
        let scan = walker.finish();
        let rows = scan.rows;
        let text = rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|(_, cell)| cell.trim())
                    .collect::<Vec<_>>()
                    .join("  ")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let text = text.trim().to_owned();
        grids.extend(tables(page, &rows));
        let layer = classify_page(scan.glyphs, scan.broken_glyphs, scan.images);
        pages.push(PdfPage {
            page,
            chars: text.chars().count(),
            text,
            glyphs: scan.glyphs,
            broken_glyphs: scan.broken_glyphs,
            images: scan.images,
            forms: scan.forms,
            layer,
        });
    }
    let layer = classify_document(&pages);
    let needs_ocr_fallback = pages.is_empty()
        || pages
            .iter()
            .any(|page| page.text.is_empty() || page.layer.needs_ocr());
    let text = pages
        .iter()
        .map(|page| page.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(ParseOutcome {
        text,
        pages,
        tables: grids,
        needs_ocr_fallback,
        layer,
    })
}

fn pdf_error(error: lopdf::Error) -> ParseError {
    if matches!(
        error,
        lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })
    ) {
        ParseError::Limit
    } else {
        ParseError::Pdf(error)
    }
}
