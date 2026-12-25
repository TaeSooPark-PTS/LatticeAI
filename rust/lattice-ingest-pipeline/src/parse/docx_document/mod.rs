//! Word documents that are edited in place, with every change recorded as a tracked change.
//!
//! A change touches only the text runs it has to. What it removes stays in the document as a
//! deletion and what it adds is marked as an insertion, so Word shows both and can take them back.
//! Styles, notes, pictures and all other parts of the package stay as they are.

mod edit;
mod scan;

#[cfg(test)]
mod tests;

pub use edit::{DocxChange, DocxPatch, DocxProposal};

use std::collections::HashMap;

use lattice_base::runtime::sha256_bytes;

use super::ooxml::Package;
use super::ParseError;
use scan::Paragraph;

/// The name that tracked changes carry.
pub const AUTHOR: &str = "Lattice AI";

const SIGNATURES: &str = "_xmlsignatures/";
const STORIES: [&str; 4] = ["/header", "/footer", "/footnotes", "/endnotes"];

struct Part {
    name: String,
    xml: Vec<u8>,
}

/// A paragraph as a reader sees it, with tracked insertions and without deletions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocxBlock {
    /// The part and the number of the paragraph in it, such as `document:12`. It is only valid
    /// for the document with the same hash.
    pub id: String,
    /// `\u{FFFC}` stands for a picture, note mark, formula or other object, `\n` for a line break.
    pub text: String,
}

/// A Word document with the byte places of its text.
pub struct DocxDocument {
    bytes: Vec<u8>,
    sha256: String,
    parts: Vec<Part>,
    blocks: Vec<DocxBlock>,
    /// One entry for each block.
    paragraphs: Vec<Paragraph>,
    positions: HashMap<String, usize>,
    /// The text of each part without the changes that are tracked in it.
    originals: Vec<String>,
    /// The highest number that marks in the document carry.
    last_mark: u32,
}

impl DocxDocument {
    pub fn open(bytes: &[u8]) -> Result<Self, ParseError> {
        lattice_knowledge::archive_limits::check_size(bytes.len() as u64, super::INPUT_LIMIT)
            .map_err(|_| ParseError::Limit)?;
        let mut package = Package::open(bytes)?;
        if package.names().any(|name| name.starts_with(SIGNATURES)) {
            return Err(ParseError::Unsupported(
                "signed document, whose signature a change would break".into(),
            ));
        }
        let main = package
            .relationships("")?
            .into_values()
            .find(|part| part.relation_type.ends_with("/officeDocument"))
            .ok_or(ParseError::Xml)?
            .path;
        let mut names = vec![main.clone()];
        let (folder, file) = main.rsplit_once('/').unwrap_or(("", &main));
        let related = format!("{folder}/_rels/{file}.rels");
        if package
            .names()
            .any(|name| name == related.trim_start_matches('/'))
        {
            let mut stories: Vec<String> = package
                .relationships(&main)?
                .into_values()
                .filter(|part| {
                    STORIES
                        .iter()
                        .any(|kind| part.relation_type.ends_with(kind))
                })
                .map(|part| part.path)
                .collect();
            stories.sort();
            stories.dedup();
            names.extend(stories);
        }
        let mut document = Self {
            bytes: bytes.to_vec(),
            sha256: sha256_bytes(bytes),
            parts: Vec::new(),
            blocks: Vec::new(),
            paragraphs: Vec::new(),
            positions: HashMap::new(),
            originals: Vec::new(),
            last_mark: 0,
        };
        for name in names {
            let xml = package.part(&name)?;
            document.add_part(name, xml)?;
        }
        Ok(document)
    }

    fn add_part(&mut self, name: String, xml: Vec<u8>) -> Result<(), ParseError> {
        let found = scan::scan(self.parts.len(), &xml)?;
        let file = name.rsplit('/').next().unwrap_or(&name);
        let label = file.strip_suffix(".xml").unwrap_or(file);
        for (number, paragraph) in found.paragraphs.into_iter().enumerate() {
            let id = format!("{label}:{number}");
            self.positions.insert(id.clone(), self.blocks.len());
            self.blocks.push(DocxBlock {
                id,
                text: paragraph.text(),
            });
            self.paragraphs.push(paragraph);
        }
        self.originals.push(found.original);
        self.last_mark = self.last_mark.max(found.last_mark);
        self.parts.push(Part { name, xml });
        Ok(())
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn blocks(&self) -> &[DocxBlock] {
        &self.blocks
    }
}
