use serde::{Deserialize, Serialize};

/// Where a paragraph stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockPlace {
    Body,
    /// A table cell. `table` is a position in the tables of the document.
    Cell {
        table: usize,
        row: u32,
        col: u32,
    },
    /// The caption of a table, or of another object without a table number.
    Caption {
        table: Option<usize>,
    },
    TextBox,
    /// A header, note or other text outside the body, as a position in the stories.
    Story {
        story: usize,
    },
}

/// One paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    /// The part and the number of the paragraph in it, such as `section0:12`. It is only valid
    /// for the document with the same hash.
    pub id: String,
    pub place: BlockPlace,
    /// The paragraph that holds the object around this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// All text, that of tracked insertions and deletions included. `\u{FFFC}` stands for a
    /// table, picture, note mark or other object, `\n` for a line break.
    pub text: String,
    /// SHA-256 of the XML of the paragraph.
    pub sha256: String,
}

/// A cell of a table. Merged cells appear once, with their span.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HwpxCell {
    pub row: u32,
    pub col: u32,
    pub row_span: u32,
    pub col_span: u32,
    pub header: bool,
    /// The paragraphs directly in the cell.
    pub blocks: Vec<String>,
}

/// A table with all its cells in document order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HwpxGrid {
    /// The paragraph that holds the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<String>,
    pub cells: Vec<HwpxCell>,
    pub caption: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryKind {
    Header,
    Footer,
    Footnote,
    Endnote,
    HiddenComment,
    MasterPage,
}

/// A place in the text of a block, in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    pub block: String,
    pub offset: usize,
}

/// Text outside the flow of the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Story {
    pub kind: StoryKind,
    /// Where the document refers to it. Master pages have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    /// The number of a note as the document stores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    /// The pages of a header or footer: `BOTH`, `EVEN` or `ODD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<String>,
    pub blocks: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackedKind {
    Insert,
    Delete,
}

/// Part of the text of a block, in bytes, end excluded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextRange {
    pub block: String,
    pub start: usize,
    pub end: usize,
}

/// A recorded insertion or deletion, which can run over several paragraphs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedChange {
    pub kind: TrackedKind,
    /// The number of the mark in the text.
    pub mark: Option<String>,
    /// The number of its entry in the document header.
    pub entry: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
    /// False when the end mark is missing. The change then reaches to the end of the part.
    pub closed: bool,
    pub ranges: Vec<TextRange>,
}

/// A saved version of the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub part: String,
    pub number: Option<String>,
    pub date: Option<String>,
    pub author: Option<String>,
    pub description: Option<String>,
}

/// Which side of the tracked changes to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextVersion {
    /// Insertions kept, deletions removed.
    Accepted,
    /// Insertions removed, deletions kept.
    Original,
}
