mod docx;
mod html;
mod ooxml;
pub mod pdf;
pub mod pdf_walk;
mod pptx;
mod xlsx;

use serde_json::{json, Map, Value};

const CONTENT_CHARS: usize = 50_000;
const PREVIEW_CHARS: usize = 500;
const INPUT_LIMIT: u64 = 32 * 1024 * 1024;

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
    Pdf,
}

impl Format {
    fn detect(ext: &str) -> Option<Self> {
        match ext {
            ".html" | ".htm" => Some(Self::Html),
            ".docx" => Some(Self::Docx),
            ".xlsx" => Some(Self::Xlsx),
            ".pptx" => Some(Self::Pptx),
            ".pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

pub fn supports(filename: &str) -> bool {
    Format::detect(&crate::pystr::py_suffix(filename).to_ascii_lowercase()).is_some()
}

pub async fn native_parse(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<Map<String, Value>>, ParseError> {
    let Some((format, ext)) = checked_format(filename, bytes)? else {
        return Ok(None);
    };
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = SLOTS.acquire().await.map_err(|_| ParseError::Task)?;
    let filename = filename.to_owned();
    let bytes = bytes.to_vec();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        parse_bytes(&filename, &bytes, format, ext).map(Some)
    })
    .await
    .map_err(|_| ParseError::Task)?
}

pub fn native_parse_bytes(
    filename: &str,
    bytes: &[u8],
) -> Result<Option<Map<String, Value>>, ParseError> {
    let Some((format, ext)) = checked_format(filename, bytes)? else {
        return Ok(None);
    };
    parse_bytes(filename, bytes, format, ext).map(Some)
}

fn checked_format(filename: &str, bytes: &[u8]) -> Result<Option<(Format, String)>, ParseError> {
    let ext = crate::pystr::py_suffix(filename).to_ascii_lowercase();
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
    lattice_core::archive_limits::check_size(bytes.len() as u64, limit)
        .map_err(|_| ParseError::Limit)?;
    Ok(Some((format, ext)))
}

fn parse_bytes(
    filename: &str,
    bytes: &[u8],
    format: Format,
    ext: String,
) -> Result<Map<String, Value>, ParseError> {
    if matches!(format, Format::Pdf) {
        let parsed = match pdf::parse(bytes) {
            Err(ParseError::Pdf(_)) if bytes.starts_with(b"%PDF-") => {
                pdf::ParseOutcome::unreadable()
            }
            result => result?,
        };
        let mut output = TextOutput::default();
        output.push(&parsed.text);
        return Ok(Map::from_iter([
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
                    .map(|page| json!({
                        "page": page.page,
                        "chars": page.chars,
                        "preview": page.text.chars().take(PREVIEW_CHARS).collect::<String>(),
                        "layer": page.layer.as_str(),
                        "glyphs": page.glyphs,
                        "broken_glyphs": page.broken_glyphs,
                        "images": page.images,
                    }))
                    .collect::<Vec<_>>()),
            ),
            ("tables".into(), json!(parsed.tables)),
            (
                "needs_ocr_fallback".into(),
                json!(parsed.needs_ocr_fallback),
            ),
            ("pdf_layer".into(), json!(parsed.layer.as_str())),
        ]));
    }
    let mut output = TextOutput::default();
    let count = match format {
        Format::Html => {
            html::read(bytes, &mut output);
            None
        }
        Format::Docx => Some(("paragraphs", docx::read(bytes, &mut output)?)),
        Format::Xlsx => Some(("sheets", xlsx::read(bytes, &mut output)?)),
        Format::Pptx => Some(("slides", pptx::read(bytes, &mut output)?)),
        Format::Pdf => unreachable!(),
    };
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
    if let Some((name, count)) = count {
        map.insert(name.into(), json!(count));
    }
    Ok(map)
}

#[derive(Default)]
struct TextOutput {
    content: String,
    chars: u64,
}

impl TextOutput {
    fn push(&mut self, text: &str) {
        let length = if text.is_ascii() {
            text.len()
        } else {
            text.chars().count()
        };
        let remaining = CONTENT_CHARS.saturating_sub(self.chars as usize);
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
        let remaining = CONTENT_CHARS.saturating_sub(self.chars as usize);
        let kept = remaining.div_ceil(width).min(count);
        if kept == 1 {
            self.push(text);
        } else if kept != 0 {
            self.push(&text.repeat(kept));
        }
        self.chars += (count - kept) as u64 * width as u64;
    }
}
