mod archive;
mod docx;
mod formulas;
mod html;
pub mod hwp;
pub mod hwpx;
pub mod hwpx_document;
mod ooxml;
pub mod pdf;
mod pdf_cursor;
mod pdf_font;
mod pdf_grid;
mod pdf_korean;
pub mod pdf_walk;
mod pptx;
mod tables;
mod workbook;
mod xlsx;

use serde_json::{json, Map, Value};

use crate::doc_ir::DocIR;
use tables::TableSink;
pub use tables::{TableIssue, TableIssueReason};
pub use workbook::read_workbook;

const CONTENT_CHARS: usize = 50_000;
pub const FULL_CONTENT_CHARS: usize = 4_000_000;
const PREVIEW_CHARS: usize = 500;
pub const INPUT_LIMIT: u64 = 64 * 1024 * 1024;
pub const COMPAT_CONTENT_CHARS: usize = CONTENT_CHARS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extraction {
    Complete,
    Partial,
    Truncated,
}

impl Extraction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Truncated => "truncated",
        }
    }

    fn of(truncated: bool, damaged: bool) -> Self {
        if truncated {
            Self::Truncated
        } else if damaged {
            Self::Partial
        } else {
            Self::Complete
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("document size or expansion limit exceeded")]
    Limit,
    #[error("invalid Office package: {0}")]
    Package(#[from] zip::result::ZipError),
    #[error("invalid Office XML")]
    Xml,
    #[error("invalid or missing Office package part: {0}")]
    Part(String),
    #[error("unsupported document: {0}")]
    Unsupported(String),
    #[error("invalid PDF: {0}")]
    Pdf(lopdf::Error),
    #[error("document parser task failed")]
    Task,
}

#[derive(Clone, Copy)]
enum Format {
    Html,
    Docx,
    Xlsx,
    Pptx,
    Hwpx,
    Hwp,
    Pdf,
}

impl Format {
    fn detect(ext: &str) -> Option<Self> {
        match ext {
            ".html" | ".htm" => Some(Self::Html),
            ".docx" => Some(Self::Docx),
            ".xlsx" => Some(Self::Xlsx),
            ".pptx" => Some(Self::Pptx),
            ".hwpx" => Some(Self::Hwpx),
            ".hwp" => Some(Self::Hwp),
            ".pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

pub fn supports(filename: &str) -> bool {
    Format::detect(&lattice_base::pystr::py_suffix(filename).to_ascii_lowercase()).is_some()
}

pub async fn native_parse(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<Map<String, Value>>, ParseError> {
    run_native_parse(filename, bytes, CONTENT_CHARS, false).await
}

/// Parses a supported document up to `FULL_CONTENT_CHARS` without the legacy 50,000-char cap.
pub async fn native_parse_full(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<Map<String, Value>>, ParseError> {
    run_native_parse(filename, bytes, FULL_CONTENT_CHARS, true).await
}

/// A document read once: the fields of [`native_parse_full`] and its tables with merged cells.
#[derive(Debug, Clone, Default)]
pub struct ParsedDocument {
    pub fields: Map<String, Value>,
    pub blocks: Vec<DocIR>,
    /// Tables that could not be represented. An empty list means that none was lost.
    pub table_issues: Vec<TableIssue>,
}

/// Parses a supported document and keeps its tables as [`DocIR::Table`] blocks, followed by its
/// formulas as [`DocIR::Math`] blocks.
///
/// Tables cover DOCX, XLSX, HWPX and PDF. Other formats report `TableIssueReason::Format`.
/// Formulas cover DOCX and HTML.
pub fn parse_document_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<ParsedDocument>, ParseError> {
    let Some((format, ext)) = checked_format(filename, bytes)? else {
        return Ok(None);
    };
    let mut sink = TableSink::default();
    let limit = FULL_CONTENT_CHARS;
    let fields = parse_bytes(filename, bytes, format, ext, limit, true, Some(&mut sink))?;
    let (mut blocks, table_issues) = sink.finish();
    let formulas = match format {
        Format::Docx => formulas::docx(bytes)?,
        Format::Html => formulas::html(bytes),
        _ => Vec::new(),
    };
    blocks.extend(formulas.into_iter().map(DocIR::Math));
    Ok(Some(ParsedDocument {
        fields,
        blocks,
        table_issues,
    }))
}

/// Runs [`parse_document_bytes`] on a blocking thread.
pub async fn parse_document(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<ParsedDocument>, ParseError> {
    if checked_format(filename, bytes)?.is_none() {
        return Ok(None);
    }
    let filename = filename.to_owned();
    let bytes = bytes.to_vec();
    on_parser_thread(move || parse_document_bytes(&filename, &bytes)).await
}

async fn on_parser_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ParseError> + Send + 'static,
) -> Result<T, ParseError> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = SLOTS.acquire().await.map_err(|_| ParseError::Task)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| ParseError::Task)?
}

async fn run_native_parse(
    filename: &str,
    bytes: &[u8],
    char_limit: usize,
    full_mode: bool,
) -> Result<Option<Map<String, Value>>, ParseError> {
    let Some((format, ext)) = checked_format(filename, bytes)? else {
        return Ok(None);
    };
    let filename = filename.to_owned();
    let bytes = bytes.to_vec();
    on_parser_thread(move || {
        parse_bytes(&filename, &bytes, format, ext, char_limit, full_mode, None).map(Some)
    })
    .await
}

pub fn native_parse_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<Map<String, Value>>, ParseError> {
    let Some((format, ext)) = checked_format(filename, bytes)? else {
        return Ok(None);
    };
    parse_bytes(filename, bytes, format, ext, CONTENT_CHARS, false, None).map(Some)
}

/// Synchronous full-document native parser without the legacy 50,000-character truncation cap.
pub fn native_parse_bytes_full(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<Map<String, Value>>, ParseError> {
    let Some((format, ext)) = checked_format(filename, bytes)? else {
        return Ok(None);
    };
    parse_bytes(filename, bytes, format, ext, FULL_CONTENT_CHARS, true, None).map(Some)
}

fn checked_format(filename: &str, bytes: &[u8]) -> Result<Option<(Format, String)>, ParseError> {
    let ext = lattice_base::pystr::py_suffix(filename).to_ascii_lowercase();
    let format = if bytes.starts_with(b"%PDF-") {
        Some(Format::Pdf)
    } else {
        Format::detect(&ext)
    };
    let Some(format) = format else {
        return Ok(None);
    };
    let limit = if matches!(format, Format::Pdf) {
        if std::env::var("LATTICEAI_NATIVE_PDF").as_deref() == Ok("0") {
            return Ok(None);
        }
        pdf::MAX_BYTES as u64
    } else {
        INPUT_LIMIT
    };
    lattice_knowledge::archive_limits::check_size(bytes.len() as u64, limit)
        .map_err(|_| ParseError::Limit)?;
    Ok(Some((format, ext)))
}

fn parse_bytes(
    filename: &str,
    bytes: &[u8],
    format: Format,
    ext: String,
    char_limit: usize,
    full_mode: bool,
    tables: Option<&mut TableSink>,
) -> Result<Map<String, Value>, ParseError> {
    if matches!(format, Format::Pdf) {
        let parsed = match pdf::parse_with_tables(bytes, tables) {
            Err(ParseError::Pdf(_)) if bytes.starts_with(b"%PDF-") => {
                pdf::ParseOutcome::unreadable()
            }
            result => result?,
        };
        let mut output = TextOutput::with_limit(char_limit);
        output.push(&parsed.text);
        let mut map = Map::from_iter([
            ("ext".into(), json!(".pdf")),
            ("filename".into(), json!(filename)),
            ("chars".into(), json!(output.chars)),
            (
                "preview".into(),
                json!(output
                    .content
                    .chars()
                    .take(PREVIEW_CHARS)
                    .collect::<String>()),
            ),
            ("content".into(), json!(output.content)),
            (
                "pages".into(),
                json!(parsed
                    .pages
                    .iter()
                    .map(|page| {
                        let mut page_obj = json!({
                            "page": page.page,
                            "chars": page.chars,
                            "preview": page.text.chars().take(PREVIEW_CHARS).collect::<String>(),
                            "layer": page.layer.as_str(),
                            "glyphs": page.glyphs,
                            "broken_glyphs": page.broken_glyphs,
                            "images": page.images,
                        });
                        if full_mode {
                            if let Some(obj) = page_obj.as_object_mut() {
                                obj.insert("text".into(), json!(page.text));
                            }
                        }
                        page_obj
                    })
                    .collect::<Vec<_>>()),
            ),
            ("tables".into(), json!(parsed.tables)),
            (
                "needs_ocr_fallback".into(),
                json!(parsed.needs_ocr_fallback),
            ),
            ("pdf_layer".into(), json!(parsed.layer.as_str())),
        ]);
        let truncated = output.chars > char_limit as u64;
        map.insert("truncated".into(), json!(truncated));
        map.insert("char_limit".into(), json!(char_limit));
        map.insert(
            "extraction".into(),
            json!(Extraction::of(truncated, false).as_str()),
        );
        return Ok(map);
    }
    let mut output = TextOutput::with_limit(char_limit);
    let mut extras: Vec<(&'static str, Value)> = Vec::new();
    let mut damaged = false;
    let mut tables = tables;
    if matches!(format, Format::Html | Format::Pptx | Format::Hwp) {
        if let Some(sink) = tables.take() {
            sink.unsupported();
        }
    }
    match format {
        Format::Html => {
            html::read(bytes, &mut output);
        }
        Format::Docx => {
            extras.push(("paragraphs", json!(docx::read(bytes, &mut output, tables)?)));
        }
        Format::Xlsx => {
            extras.push(("sheets", json!(xlsx::read(bytes, &mut output, tables)?)));
        }
        Format::Pptx => {
            extras.push(("slides", json!(pptx::read(bytes, &mut output)?)));
        }
        Format::Hwpx => {
            let outcome = hwpx::read(bytes, &mut output, tables)?;
            extras.push(("sections", json!(outcome.sections)));
            extras.push(("paragraphs", json!(outcome.paragraphs)));
            extras.push(("expanded_bytes", json!(outcome.expanded_bytes)));
            extras.push(("merged_cells", json!(outcome.merged_cells)));
            if !outcome.tables.is_empty() {
                extras.push(("tables", json!(outcome.tables)));
            }
        }
        Format::Hwp => {
            let outcome = hwp::read(bytes, &mut output)?;
            extras.push(("sections", json!(outcome.sections)));
            extras.push(("paragraphs", json!(outcome.paragraphs)));
            extras.push(("expanded_bytes", json!(outcome.expanded_bytes)));
            extras.push(("damaged_sections", json!(outcome.damaged_sections)));
            damaged = outcome.damaged_sections > 0;
        }
        Format::Pdf => unreachable!(),
    }
    let mut map = Map::from_iter([
        ("ext".into(), Value::String(ext)),
        ("filename".into(), json!(filename)),
        ("chars".into(), json!(output.chars)),
        (
            "preview".into(),
            json!(output
                .content
                .chars()
                .take(PREVIEW_CHARS)
                .collect::<String>()),
        ),
        ("content".into(), json!(output.content)),
    ]);
    for (name, value) in extras {
        map.insert(name.into(), value);
    }
    let truncated = output.chars > char_limit as u64;
    map.insert("truncated".into(), json!(truncated));
    map.insert("char_limit".into(), json!(char_limit));
    map.insert(
        "extraction".into(),
        json!(Extraction::of(truncated, damaged).as_str()),
    );
    Ok(map)
}

struct TextOutput {
    content: String,
    chars: u64,
    limit: usize,
}

impl Default for TextOutput {
    fn default() -> Self {
        Self::with_limit(CONTENT_CHARS)
    }
}

impl TextOutput {
    fn with_limit(limit: usize) -> Self {
        Self {
            content: String::new(),
            chars: 0,
            limit,
        }
    }

    fn sub_buffer(&self) -> Self {
        Self::with_limit(self.limit)
    }

    fn push(&mut self, text: &str) {
        let length = if text.is_ascii() {
            text.len()
        } else {
            text.chars().count()
        };
        let remaining = self.limit.saturating_sub(self.chars as usize);
        if length <= remaining {
            self.content.push_str(text);
        } else if remaining != 0 {
            let end = if text.is_ascii() {
                remaining
            } else {
                text.char_indices()
                    .nth(remaining)
                    .map_or(text.len(), |(at, _)| at)
            };
            self.content.push_str(&text[..end]);
        }
        self.chars += length as u64;
    }

    fn join(&mut self, other: &Self) {
        let stored = if other.content.is_ascii() {
            other.content.len()
        } else {
            other.content.chars().count()
        };
        self.push(&other.content);
        self.chars += other.chars - stored as u64;
    }

    fn repeat(&mut self, text: &str, count: usize) {
        let width = text.len();
        if width == 0 || count == 0 {
            return;
        }
        let remaining = self.limit.saturating_sub(self.chars as usize);
        let kept = remaining.div_ceil(width).min(count);
        if kept == 1 {
            self.push(text);
        } else if kept != 0 {
            self.push(&text.repeat(kept));
        }
        self.chars += (count - kept) as u64 * width as u64;
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn build_zip(items: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in items {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .expect("start_file");
            writer.write_all(body).expect("write");
        }
        writer.finish().expect("finish").into_inner()
    }

    #[test]
    fn native_parse_full_lifts_the_50000_char_cap_for_large_documents() {
        let repeated =
            "<p>LatticeAI long-form enterprise specification paragraph. </p>".repeat(2_000);
        let html = format!("<html><body>{repeated}</body></html>");
        let legacy = native_parse_bytes("long.html", html.as_bytes())
            .expect("legacy parse")
            .expect("some");
        let full = native_parse_bytes_full("long.html", html.as_bytes())
            .expect("full parse")
            .expect("some");
        assert_eq!(legacy["content"].as_str().unwrap().chars().count(), 50_000);
        let full_len = full["content"].as_str().unwrap().chars().count();
        assert!(full_len > 100_000, "expected >100k chars, got {full_len}");
        assert_eq!(full["truncated"], json!(false));
        assert_eq!(full["chars"], json!(full_len as u64));
    }

    #[test]
    fn hwpx_parses_korean_paragraphs_and_tables() {
        let section0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p><hp:run><hp:t>2026년 공공조달 표준계약서</hp:t></hp:run></hp:p>
  <hp:tbl>
    <hp:tr>
      <hp:tc><hp:p><hp:run><hp:t>항목</hp:t></hp:run></hp:p></hp:tc>
      <hp:tc><hp:p><hp:run><hp:t>금액</hp:t></hp:run></hp:p></hp:tc>
    </hp:tr>
    <hp:tr>
      <hp:tc><hp:p><hp:run><hp:t>클라우드 인프라</hp:t></hp:run></hp:p></hp:tc>
      <hp:tc><hp:p><hp:run><hp:t>1억 2천만 원</hp:t></hp:run></hp:p></hp:tc>
    </hp:tr>
  </hp:tbl>
</hs:sec>"#
            .as_bytes();
        let bytes = build_zip(&[
            ("mimetype", b"application/hwp+zip"),
            ("Contents/section0.xml", section0),
        ]);
        assert!(supports("contract.hwpx"));
        let parsed = native_parse_bytes_full("contract.hwpx", &bytes)
            .expect("parse hwpx")
            .expect("some");
        let content = parsed["content"].as_str().unwrap();
        assert!(content.contains("2026년 공공조달 표준계약서"));
        assert!(content.contains("클라우드 인프라 | 1억 2천만 원"));
        assert_eq!(parsed["sections"], json!(1));
        assert_eq!(parsed["tables"].as_array().unwrap().len(), 1);
    }

    fn build_minimal_hwp(paragraph: &str) -> Vec<u8> {
        let mut para_payload = Vec::new();
        for unit in paragraph.encode_utf16() {
            para_payload.extend_from_slice(&unit.to_le_bytes());
        }
        let header_word: u32 = 67u32 | ((para_payload.len() as u32) << 20);
        let mut raw_section = Vec::new();
        raw_section.extend_from_slice(&header_word.to_le_bytes());
        raw_section.extend_from_slice(&para_payload);
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&raw_section).expect("deflate write");
        let compressed_section = encoder.finish().expect("deflate finish");

        let mut file_header = vec![0u8; 256];
        file_header[..17].copy_from_slice(b"HWP Document File");
        file_header[36..40].copy_from_slice(&1u32.to_le_bytes());

        let mut header_sec = vec![0u8; 512];
        header_sec[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        header_sec[24..26].copy_from_slice(&0x003Eu16.to_le_bytes());
        header_sec[26..28].copy_from_slice(&3u16.to_le_bytes());
        header_sec[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes());
        header_sec[30..32].copy_from_slice(&9u16.to_le_bytes());
        header_sec[32..34].copy_from_slice(&6u16.to_le_bytes());
        header_sec[44..48].copy_from_slice(&1u32.to_le_bytes());
        header_sec[48..52].copy_from_slice(&1u32.to_le_bytes());
        header_sec[56..60].copy_from_slice(&0u32.to_le_bytes());
        header_sec[60..64].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes());
        header_sec[68..72].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes());
        for idx in 0..109 {
            let val = if idx == 0 { 0u32 } else { 0xFFFF_FFFFu32 };
            header_sec[76 + idx * 4..80 + idx * 4].copy_from_slice(&val.to_le_bytes());
        }

        let mut fat_sec = vec![0xFFu8; 512];
        let set_fat = |buf: &mut [u8], sid: usize, val: u32| {
            buf[sid * 4..sid * 4 + 4].copy_from_slice(&val.to_le_bytes());
        };
        set_fat(&mut fat_sec, 0, 0xFFFF_FFFD);
        set_fat(&mut fat_sec, 1, 0xFFFF_FFFE);
        set_fat(&mut fat_sec, 2, 0xFFFF_FFFE);
        set_fat(&mut fat_sec, 3, 0xFFFF_FFFE);

        let make_dir =
            |name: &str, obj_type: u8, left: u32, right: u32, child: u32, start: u32, size: u32| {
                let mut e = vec![0u8; 128];
                let utf16: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
                for (i, u) in utf16.iter().enumerate() {
                    e[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
                }
                e[64..66].copy_from_slice(&((utf16.len() * 2) as u16).to_le_bytes());
                e[66] = obj_type;
                e[68..72].copy_from_slice(&left.to_le_bytes());
                e[72..76].copy_from_slice(&right.to_le_bytes());
                e[76..80].copy_from_slice(&child.to_le_bytes());
                e[116..120].copy_from_slice(&start.to_le_bytes());
                e[120..124].copy_from_slice(&size.to_le_bytes());
                e
            };
        let mut dir_sec = Vec::with_capacity(512);
        dir_sec.extend_from_slice(&make_dir(
            "Root Entry",
            5,
            0xFFFF_FFFF,
            0xFFFF_FFFF,
            1,
            0xFFFF_FFFE,
            0,
        ));
        dir_sec.extend_from_slice(&make_dir(
            "FileHeader",
            2,
            0xFFFF_FFFF,
            2,
            0xFFFF_FFFF,
            2,
            file_header.len() as u32,
        ));
        dir_sec.extend_from_slice(&make_dir("BodyText", 1, 0xFFFF_FFFF, 0xFFFF_FFFF, 3, 0, 0));
        dir_sec.extend_from_slice(&make_dir(
            "Section0",
            2,
            0xFFFF_FFFF,
            0xFFFF_FFFF,
            0xFFFF_FFFF,
            3,
            compressed_section.len() as u32,
        ));

        let mut sec2 = vec![0u8; 512];
        sec2[..file_header.len()].copy_from_slice(&file_header);
        let mut sec3 = vec![0u8; 512];
        sec3[..compressed_section.len()].copy_from_slice(&compressed_section);

        let mut cfb = Vec::with_capacity(512 * 5);
        cfb.extend_from_slice(&header_sec);
        cfb.extend_from_slice(&fat_sec);
        cfb.extend_from_slice(&dir_sec);
        cfb.extend_from_slice(&sec2);
        cfb.extend_from_slice(&sec3);
        cfb
    }

    #[test]
    fn hwp5_parses_compressed_korean_body_text() {
        let bytes = build_minimal_hwp("한글 5.0 공문서 본문 테스트: 단가 120만 원");
        assert!(supports("notice.hwp"));
        let parsed = native_parse_bytes_full("notice.hwp", &bytes)
            .expect("parse hwp")
            .expect("some");
        assert_eq!(parsed["sections"], json!(1));
        assert_eq!(parsed["paragraphs"], json!(1));
        assert!(parsed["content"]
            .as_str()
            .unwrap()
            .contains("한글 5.0 공문서 본문 테스트: 단가 120만 원"));
    }
}
