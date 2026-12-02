use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub x0: f32,
    pub top: f32,
    pub x1: f32,
    pub bottom: f32,
}

impl BoundingBox {
    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub fn union(&self, other: &BoundingBox) -> BoundingBox {
        BoundingBox {
            x0: self.x0.min(other.x0),
            top: self.top.min(other.top),
            x1: self.x1.max(other.x1),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutChar {
    pub text: String,
    pub bbox: BoundingBox,
    #[serde(default)]
    pub font_size: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuledLine {
    pub bbox: BoundingBox,
    pub horizontal: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextLine {
    pub text: String,
    pub bbox: BoundingBox,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageImage {
    pub bbox: BoundingBox,
    pub pixel_width: u32,
    pub pixel_height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableGrid {
    pub page: u32,
    pub bbox: BoundingBox,
    pub rows: Vec<Vec<String>>,
    pub ruled: bool,
}

impl TableGrid {
    pub fn column_count(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    pub fn to_markdown(&self) -> String {
        let columns = self.column_count();
        if columns == 0 {
            return String::new();
        }
        let render = |row: &Vec<String>| {
            let mut cells: Vec<String> = row
                .iter()
                .map(|cell| cell.replace('|', "\\|").replace('\n', " "))
                .collect();
            cells.resize(columns, String::new());
            format!("| {} |", cells.join(" | "))
        };
        let mut lines = Vec::with_capacity(self.rows.len() + 1);
        for (index, row) in self.rows.iter().enumerate() {
            lines.push(render(row));
            if index == 0 {
                lines.push(format!("|{}", " --- |".repeat(columns)));
            }
        }
        lines.join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageLayout {
    pub index: u32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    #[serde(default)]
    pub lines: Vec<TextLine>,
    #[serde(default)]
    pub rules: Vec<RuledLine>,
    #[serde(default)]
    pub images: Vec<PageImage>,
    #[serde(default)]
    pub chars: Vec<LayoutChar>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DocumentParseOptions {
    #[serde(default)]
    pub include_layout: bool,
    #[serde(default)]
    pub include_chars: bool,
    #[serde(default)]
    pub max_pages: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentParseRequest {
    pub filename: String,
    pub bytes: Vec<u8>,
    #[serde(default)]
    pub options: DocumentParseOptions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedDocument {
    pub filename: String,
    pub ext: String,
    pub parser: String,
    pub text: String,
    #[serde(default)]
    pub pages: Option<u32>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    #[serde(default)]
    pub tables: Vec<TableGrid>,
    #[serde(default)]
    pub layout: Vec<PageLayout>,
}

pub trait DocumentParser: Send + Sync {
    fn parser_id(&self) -> String;
    fn accepts(&self, ext: &str) -> bool;
    fn parse(&self, request: DocumentParseRequest) -> BoxFuture<'_, HarnessResult<ParsedDocument>>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptionRequest {
    pub audio: Vec<u8>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    #[serde(default)]
    pub segments: Vec<TranscriptSegment>,
    #[serde(default)]
    pub language: Option<String>,
    pub model_id: String,
    pub provider: String,
    pub duration_ms: u64,
}

pub trait Transcriber: Send + Sync {
    fn model_id(&self) -> String;
    fn provider(&self) -> String;
    fn transcribe(&self, request: TranscriptionRequest)
        -> BoxFuture<'_, HarnessResult<Transcript>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_render_as_padded_markdown() {
        let table = TableGrid {
            page: 1,
            bbox: BoundingBox {
                x0: 0.0,
                top: 0.0,
                x1: 10.0,
                bottom: 10.0,
            },
            rows: vec![vec!["Name".into(), "Score".into()], vec!["a|b".into()]],
            ruled: true,
        };
        assert_eq!(table.column_count(), 2);
        assert_eq!(
            table.to_markdown(),
            "| Name | Score |\n| --- | --- |\n| a\\|b |  |"
        );
    }

    #[test]
    fn boxes_union_and_measure() {
        let a = BoundingBox {
            x0: 1.0,
            top: 2.0,
            x1: 3.0,
            bottom: 4.0,
        };
        let b = BoundingBox {
            x0: 0.0,
            top: 3.0,
            x1: 5.0,
            bottom: 3.5,
        };
        let joined = a.union(&b);
        assert_eq!(
            (joined.x0, joined.top, joined.x1, joined.bottom),
            (0.0, 2.0, 5.0, 4.0)
        );
        assert_eq!(joined.width(), 5.0);
        assert_eq!(joined.height(), 2.0);
    }
}
