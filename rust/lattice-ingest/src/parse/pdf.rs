use std::collections::BTreeMap;

use lopdf::{content::Content, Document, Encoding, LoadOptions, Object, ObjectId};
use serde::Serialize;

use super::ParseError;

pub const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PAGES: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PdfPage {
    pub page: u32,
    pub chars: usize,
    pub text: String,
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
}

#[derive(Default)]
struct TextPosition {
    x: f32,
    y: f32,
    leading: f32,
}

#[derive(Default)]
struct VisualRow {
    y: f32,
    cells: Vec<(f32, String)>,
}

fn number(operands: &[Object], index: usize) -> f32 {
    operands
        .get(index)
        .and_then(|obj| obj.as_float().ok())
        .unwrap_or(0.0)
}

fn decode_text(operands: &[Object], encoding: &Encoding<'_>, output: &mut String) {
    for operand in operands {
        match operand {
            Object::String(bytes, _) => {
                if let Ok(text) = Document::decode_text(encoding, bytes) {
                    output.push_str(&text);
                }
            }
            Object::Array(items) => {
                for item in items {
                    if !matches!(item, Object::Array(_)) {
                        decode_text(std::slice::from_ref(item), encoding, output);
                    }
                }
            }
            Object::Integer(gap) if *gap < -150 => output.push(' '),
            Object::Real(gap) if *gap < -150.0 => output.push(' '),
            _ => {}
        }
    }
}

fn text_rows(doc: &Document, id: ObjectId, bytes: &[u8]) -> Result<Vec<VisualRow>, lopdf::Error> {
    let content = Content::decode(bytes)?;
    let fonts = doc.get_page_fonts(id)?;
    let encodings: BTreeMap<_, _> = fonts
        .iter()
        .filter_map(|(name, font)| {
            font.get_font_encoding_with_limit(doc, MAX_BYTES)
                .ok()
                .map(|encoding| (name.as_slice(), encoding))
        })
        .collect();
    let mut rows: Vec<VisualRow> = Vec::new();
    let mut position = TextPosition::default();
    let mut encoding = None;
    let mut moved = true;
    let mut new_object = false;
    for operation in content.operations {
        let operands = &operation.operands;
        let operator = operation.operator.as_str();
        match operator {
            "BT" => {
                position.x = 0.0;
                position.y = 0.0;
                moved = true;
                new_object = true;
            }
            "Tf" => {
                encoding = operands
                    .first()
                    .and_then(|value| value.as_name().ok())
                    .and_then(|name| encodings.get(name))
            }
            "Tm" => {
                position.x = number(operands, 4);
                position.y = number(operands, 5);
                moved = true;
            }
            "Td" | "TD" => {
                position.x += number(operands, 0);
                let dy = number(operands, 1);
                position.y += dy;
                if operator == "TD" {
                    position.leading = -dy;
                }
                moved = true;
            }
            "TL" => position.leading = number(operands, 0),
            "T*" | "'" | "\"" => {
                position.y -= position.leading;
                moved = true;
            }
            _ => {}
        }
        if !matches!(operator, "Tj" | "TJ" | "'" | "\"") {
            continue;
        }
        let Some(encoding) = encoding else { continue };
        let mut text = String::new();
        let text_operands = if operator == "\"" {
            operands.get(2..).unwrap_or_default()
        } else {
            operands
        };
        decode_text(text_operands, encoding, &mut text);
        if rows
            .last()
            .is_none_or(|row| (position.y - row.y).abs() > 2.0)
            || (new_object && position.x == 0.0 && position.y == 0.0)
        {
            rows.push(VisualRow {
                y: position.y,
                cells: Vec::new(),
            });
        }
        let row = rows.last_mut().expect("row for text");
        if let Some((_, previous)) = row
            .cells
            .last_mut()
            .filter(|(x, _)| !moved || (position.x - *x).abs() < 12.0)
        {
            previous.push_str(&text);
        } else {
            row.cells.push((position.x, text));
        }
        moved = false;
        new_object = false;
    }
    for row in &mut rows {
        row.cells.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    Ok(rows)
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
        let rows = text_rows(&doc, id, &content).map_err(pdf_error)?;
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
        pages.push(PdfPage {
            page,
            chars: text.chars().count(),
            text,
        });
    }
    let needs_ocr_fallback = pages.is_empty() || pages.iter().any(|page| page.text.is_empty());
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
