//! HWPX documents that are read without loss and edited in place.
//!
//! Every paragraph of the body, of table cells, notes, headers, footers and text boxes becomes a
//! [`Block`] with a hash of its XML. A [`BlockPatch`] changes only the bytes it has to: all other
//! bytes of the part stay, and all other entries of the package are copied as they are.

mod edit;
mod model;
mod scan;
mod write;

#[cfg(test)]
mod tests;

pub use edit::{BlockChange, ChangeKind, ChangedPart, EditError, HwpxProposal, ProposalNote};
pub use edit::{BlockPatch, Position};
pub use model::{
    Anchor, Block, BlockPlace, HwpxCell, HwpxGrid, Revision, Story, StoryKind, TextRange,
    TextVersion, TrackedChange, TrackedKind,
};

use std::collections::HashMap;

use lattice_base::runtime::sha256_bytes;

use super::archive::Archive;
use super::hwpx::section_order;
use super::ooxml::{attribute, visit, Xml};
use super::ParseError;
use scan::Paragraph;

/// An XML part that holds paragraphs.
struct Part {
    name: String,
    xml: Vec<u8>,
}

/// A HWPX document with the byte places of its text.
pub struct HwpxDocument {
    bytes: Vec<u8>,
    sha256: String,
    parts: Vec<Part>,
    names: Vec<String>,
    blocks: Vec<Block>,
    /// One entry for each block.
    paragraphs: Vec<Paragraph>,
    positions: HashMap<String, usize>,
    tables: Vec<HwpxGrid>,
    stories: Vec<Story>,
    changes: Vec<TrackedChange>,
    revisions: Vec<Revision>,
}

fn encrypted(archive: &mut Archive<'_>) -> Result<bool, ParseError> {
    let manifest = archive
        .names()
        .iter()
        .find(|name| name.eq_ignore_ascii_case("META-INF/manifest.xml"))
        .cloned();
    let Some(name) = manifest else {
        return Ok(false);
    };
    let mark = b"encryption-data";
    let xml = archive.part(&name)?;
    Ok(xml.windows(mark.len()).any(|window| window == mark))
}

/// The number of a `Contents/masterpage0.xml` part.
fn master_page_order(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let digits = lower
        .strip_prefix("contents/masterpage")?
        .strip_suffix(".xml")?;
    digits.parse().ok()
}

impl HwpxDocument {
    pub fn open(bytes: &[u8]) -> Result<Self, ParseError> {
        lattice_knowledge::archive_limits::check_size(bytes.len() as u64, super::INPUT_LIMIT)
            .map_err(|_| ParseError::Limit)?;
        let mut archive = Archive::open(bytes)?;
        if encrypted(&mut archive)? {
            return Err(ParseError::Unsupported(
                "password-protected HWPX document".into(),
            ));
        }
        let names = archive.names().to_vec();
        let mut ordered: Vec<(bool, u32, &String)> = names
            .iter()
            .filter_map(|name| {
                section_order(name)
                    .map(|order| (false, order, name))
                    .or_else(|| master_page_order(name).map(|order| (true, order, name)))
            })
            .collect();
        ordered.sort();
        if ordered.first().is_none_or(|(master, ..)| *master) {
            return Err(ParseError::Part("Contents/section0.xml".into()));
        }
        let mut scan = scan::Scan::default();
        let mut parts = Vec::new();
        for (index, (_, _, name)) in ordered.into_iter().enumerate() {
            let xml = archive.part(name)?;
            scan.part(index, name, &xml)?;
            parts.push(Part {
                name: name.clone(),
                xml,
            });
        }
        let mut document = Self {
            bytes: bytes.to_vec(),
            sha256: sha256_bytes(bytes),
            parts,
            positions: scan
                .blocks
                .iter()
                .enumerate()
                .map(|(index, block)| (block.id.clone(), index))
                .collect(),
            blocks: scan.blocks,
            paragraphs: scan.paragraphs,
            tables: scan.tables,
            stories: scan.stories,
            changes: scan.changes,
            revisions: Vec::new(),
            names,
        };
        document.describe_changes(&mut archive)?;
        document.read_revisions(&mut archive)?;
        Ok(document)
    }

    /// Adds author and date from the document header to the tracked changes.
    fn describe_changes(&mut self, archive: &mut Archive<'_>) -> Result<(), ParseError> {
        let header = self
            .names
            .iter()
            .find(|name| name.eq_ignore_ascii_case("Contents/header.xml"));
        let Some(header) = header.filter(|_| !self.changes.is_empty()) else {
            return Ok(());
        };
        let mut authors = HashMap::new();
        let mut entries = HashMap::new();
        visit(&archive.part(header)?, "head", |event, _| {
            if let Xml::Start(tag) = event {
                match tag.local_name().as_ref() {
                    "trackChangeAuthor" => {
                        authors.insert(attribute(tag, "id")?, attribute(tag, "name")?);
                    }
                    "trackChange" => {
                        let entry = (attribute(tag, "authorID")?, attribute(tag, "date")?);
                        entries.insert(attribute(tag, "id")?, entry);
                    }
                    _ => {}
                }
            }
            Ok(())
        })?;
        for change in &mut self.changes {
            if let Some((author, date)) = entries.get(&change.entry) {
                change.author = authors.get(author).cloned().flatten();
                change.date.clone_from(date);
            }
        }
        Ok(())
    }

    /// Reads the list of saved versions. Their stored differences stay in the package untouched.
    fn read_revisions(&mut self, archive: &mut Archive<'_>) -> Result<(), ParseError> {
        for name in &self.names {
            let lower = name.to_ascii_lowercase();
            if !lower.contains("history") || !lower.ends_with(".xml") {
                continue;
            }
            let xml = archive.part(name)?;
            let mut found = Vec::new();
            let read = visit(&xml, "history", |event, _| {
                if let Xml::Start(tag) = event {
                    if tag.local_name().as_ref() == "historyEntry" {
                        found.push(Revision {
                            part: name.clone(),
                            number: attribute(tag, "revisionNumber")?,
                            date: attribute(tag, "revisionDate")?,
                            author: attribute(tag, "revisionAuthor")?,
                            description: attribute(tag, "revisionDesc")?,
                        });
                    }
                }
                Ok(())
            });
            // WHY: the root of this part differs between writers and the part is only listed.
            if read.is_ok() {
                self.revisions.extend(found);
            }
        }
        Ok(())
    }

    /// The file exactly as it was opened.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// The names of all package entries in their order.
    pub fn entries(&self) -> &[String] {
        &self.names
    }

    /// All paragraphs in document order, sections before master pages.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn block(&self, id: &str) -> Option<&Block> {
        self.positions.get(id).map(|index| &self.blocks[*index])
    }

    /// The XML of a paragraph as the document writes it.
    pub fn block_xml(&self, id: &str) -> Option<&[u8]> {
        let paragraph = &self.paragraphs[*self.positions.get(id)?];
        Some(&self.parts[paragraph.part].xml[paragraph.range.0..paragraph.range.1])
    }

    pub fn tables(&self) -> &[HwpxGrid] {
        &self.tables
    }

    /// Headers, footers, footnotes, endnotes, hidden comments and master pages.
    pub fn stories(&self) -> &[Story] {
        &self.stories
    }

    pub fn changes(&self) -> &[TrackedChange] {
        &self.changes
    }

    pub fn revisions(&self) -> &[Revision] {
        &self.revisions
    }

    /// The text of several blocks, one line for each.
    pub fn text_of(&self, ids: &[String]) -> String {
        let texts: Vec<&str> = ids
            .iter()
            .filter_map(|id| self.block(id))
            .map(|block| block.text.as_str())
            .collect();
        texts.join("\n")
    }

    /// The text of a block with its tracked changes accepted or rejected.
    pub fn text_version(&self, id: &str, version: TextVersion) -> Option<String> {
        let block = self.block(id)?;
        let dropped = match version {
            TextVersion::Accepted => TrackedKind::Delete,
            TextVersion::Original => TrackedKind::Insert,
        };
        let mut ranges: Vec<(usize, usize)> = self
            .changes
            .iter()
            .filter(|change| change.kind == dropped)
            .flat_map(|change| &change.ranges)
            .filter(|range| range.block == id)
            .map(|range| (range.start, range.end))
            .collect();
        ranges.sort_unstable();
        let mut output = String::new();
        let mut at = 0;
        for (start, end) in ranges {
            output.push_str(block.text.get(at..start.max(at)).unwrap_or_default());
            at = end.max(at);
        }
        output.push_str(&block.text[at..]);
        Some(output)
    }
}
