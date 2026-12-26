//! Format-independent document blocks. Parsers fill them once and every consumer reads them.

mod chunks;
mod table;
mod transcript;

#[cfg(test)]
mod tests;

pub use chunks::table_chunks;
pub use table::{
    BBox, Cell, HeaderBasis, ParentCell, Table, TableError, TableFormat, TableNote, TableParts,
    TableSource, MAX_COVERED_SLOTS,
};

pub use transcript::{transcript_chunks, Transcript};

use serde::{Deserialize, Serialize};

use crate::math::Math;

/// One block of a parsed document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DocIR {
    Table(Table),
    Math(Math),
    Transcript(Transcript),
}

impl DocIR {
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    pub fn as_math(&self) -> Option<&Math> {
        match self {
            Self::Math(math) => Some(math),
            _ => None,
        }
    }

    pub fn as_transcript(&self) -> Option<&Transcript> {
        match self {
            Self::Transcript(transcript) => Some(transcript),
            _ => None,
        }
    }
}
