//! Texts as the numbers that a model knows.

use std::fmt;

use lattice_pack_sdk::{PackError, PackResult};
use tokenizers::Tokenizer;

/// How a text becomes numbers and back.
pub enum Words {
    /// Every byte is a word, for models without a table of their own.
    Bytes,
    Table(Box<Tokenizer>),
}

impl fmt::Debug for Words {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Bytes => "Bytes",
            Self::Table(_) => "Table",
        })
    }
}

fn wrong(error: &impl ToString) -> PackError {
    PackError::invalid(error.to_string()).at("/inputs/tokenizer")
}

impl Words {
    /// Reads a `tokenizer.json`.
    pub fn read(file: &[u8]) -> PackResult<Self> {
        let mut table = Tokenizer::from_bytes(file).map_err(|error| wrong(&error))?;
        table.with_padding(None);
        table.with_truncation(None).map_err(|error| wrong(&error))?;
        Ok(Self::Table(Box::new(table)))
    }

    pub fn numbers(&self, text: &str) -> PackResult<Vec<u32>> {
        match self {
            Self::Bytes => Ok(text.bytes().map(u32::from).collect()),
            Self::Table(table) => {
                let found = table.encode(text, true).map_err(|error| wrong(&error))?;
                Ok(found.get_ids().to_vec())
            }
        }
    }

    pub fn text(&self, numbers: &[u32]) -> PackResult<String> {
        match self {
            Self::Bytes => {
                let bytes: Vec<u8> = numbers
                    .iter()
                    .filter_map(|number| u8::try_from(*number).ok())
                    .collect();
                Ok(String::from_utf8_lossy(&bytes).into_owned())
            }
            Self::Table(table) => table.decode(numbers, true).map_err(|error| wrong(&error)),
        }
    }

    /// Whether every number that a text can become has a place in a model of this size.
    pub fn fits(&self, vocab: usize) -> bool {
        match self {
            Self::Bytes => vocab >= 256,
            Self::Table(table) => table.get_vocab_size(true) <= vocab,
        }
    }
}
