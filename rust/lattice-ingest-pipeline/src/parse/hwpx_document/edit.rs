use std::collections::{BTreeMap, HashMap, HashSet};

use lattice_base::runtime::{sha256_bytes, sha256_text};
use serde::{Deserialize, Serialize};

use super::super::rewrite;
use super::super::ParseError;
use super::model::BlockPlace;
use super::scan::{Paragraph, Unit, UnitKind, OBJECT};
use super::HwpxDocument;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Before,
    After,
}

/// One change to a document. `expected` is the text that the change was written for: when the
/// document holds another text, nothing is changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BlockPatch {
    /// Gives a paragraph a new text. The parts of the old text at its start and end that stay
    /// the same keep their formatting, and objects among them stay.
    ReplaceText {
        block: String,
        expected: String,
        text: String,
    },
    /// Adds a paragraph that looks like the one beside it.
    InsertParagraph {
        block: String,
        position: Position,
        expected: String,
        text: String,
    },
    DeleteParagraph {
        block: String,
        expected: String,
    },
    /// Gives a table cell a new text with one line for each paragraph.
    SetCellText {
        table: usize,
        row: u32,
        col: u32,
        expected: String,
        text: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error("there is no paragraph {0}")]
    UnknownBlock(String),
    #[error("table {table} has no cell at row {row}, column {col}")]
    UnknownCell { table: usize, row: u32, col: u32 },
    #[error("{0} no longer has the expected text")]
    Stale(String),
    #[error("{0} is changed more than once")]
    Conflict(String),
    #[error("the new text has a character that a paragraph cannot hold: {0:?}")]
    InvalidText(char),
    #[error("the change in {0} would run over an object, a bookmark or a field")]
    CrossesObject(String),
    #[error("the change in {0} touches a tracked change, which has to be settled first")]
    Tracked(String),
    #[error("{0} has no place for text")]
    NoTextPlace(String),
    #[error("{0} cannot be deleted because it holds an object or is the only paragraph")]
    NotRemovable(String),
    #[error("a cell with line breaks inside of several paragraphs has to be changed by paragraph")]
    AmbiguousCell,
    #[error("the document is not the one that the proposal was made for")]
    OtherDocument,
    #[error("the result is not the one that was proposed")]
    OtherResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Replace,
    Insert,
    Delete,
}

/// What a proposal does to one paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockChange {
    pub kind: ChangeKind,
    /// The changed paragraph, or for an insertion the one beside it.
    pub block: String,
    pub place: BlockPlace,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// The content of a package entry before and after the change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedPart {
    pub name: String,
    pub before_sha256: String,
    pub after_sha256: String,
}

/// Something that a reviewer should know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalNote {
    /// The preview in the package still shows the old document until it is saved by an editor.
    StalePreview { part: String },
    /// The document records changes, but this one is not recorded in it.
    NotTracked,
}

/// A reviewed set of changes. It holds all that is needed to apply exactly these changes later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HwpxProposal {
    /// SHA-256 of the file that the changes were made for.
    pub base_sha256: String,
    pub patches: Vec<BlockPatch>,
    pub changes: Vec<BlockChange>,
    pub parts: Vec<ChangedPart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ProposalNote>,
}

/// Bytes of a part that are replaced. An insertion has an empty range.
struct Splice {
    part: usize,
    range: (usize, usize),
    text: String,
}

struct Plan<'a> {
    document: &'a HwpxDocument,
    splices: Vec<Splice>,
    changes: Vec<BlockChange>,
    replaced: HashMap<usize, String>,
    deleted: HashSet<usize>,
    /// New paragraphs by part and byte place, in the order of the patches.
    inserted: Vec<((usize, usize), String)>,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn check_text(text: &str) -> Result<(), EditError> {
    let refused = |ch: &char| {
        (ch.is_control() && *ch != '\n') || matches!(*ch, OBJECT | '\u{FFFE}' | '\u{FFFF}')
    };
    match text.chars().find(refused) {
        Some(ch) => Err(EditError::InvalidText(ch)),
        None => Ok(()),
    }
}

/// The parts before the first different character and after the last one, in bytes.
fn common(old: &str, new: &str) -> (usize, usize) {
    let start = old
        .char_indices()
        .zip(new.chars())
        .find(|((_, old), new)| old != new)
        .map_or(old.len().min(new.len()), |((at, _), _)| at);
    let end: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(old, new)| old == new)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    (start, end)
}

impl Plan<'_> {
    fn xml(&self, paragraph: &Paragraph, range: (usize, usize)) -> String {
        let xml = &self.document.parts[paragraph.part].xml;
        String::from_utf8_lossy(&xml[range.0..range.1]).into_owned()
    }

    /// The prefix that the document writes before the names of paragraph elements.
    fn prefix(&self, paragraph: &Paragraph) -> String {
        let tag = self.xml(paragraph, paragraph.tag);
        let name = tag[1..]
            .split(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '>'))
            .next()
            .unwrap_or_default();
        name.rsplit_once(':')
            .map_or_else(String::new, |(prefix, _)| format!("{prefix}:"))
    }

    /// Writes text for the inside of a text element.
    fn encode(&self, paragraph: &Paragraph, text: &str) -> String {
        let prefix = self.prefix(paragraph);
        escape(text)
            .replace('\n', &format!("<{prefix}lineBreak/>"))
            .replace('\u{A0}', &format!("<{prefix}nbSpace/>"))
            .replace('\u{2007}', &format!("<{prefix}fwSpace/>"))
    }

    fn find(&self, id: &str, expected: &str) -> Result<usize, EditError> {
        let index = *self
            .document
            .positions
            .get(id)
            .ok_or_else(|| EditError::UnknownBlock(id.into()))?;
        if self.document.blocks[index].text == expected {
            Ok(index)
        } else {
            Err(EditError::Stale(id.into()))
        }
    }

    fn splice(&mut self, paragraph: &Paragraph, range: (usize, usize), text: String) {
        self.splices.push(Splice {
            part: paragraph.part,
            range,
            text,
        });
    }

    fn change(&mut self, kind: ChangeKind, index: usize, after: Option<&str>) {
        let block = &self.document.blocks[index];
        self.changes.push(BlockChange {
            kind,
            block: block.id.clone(),
            place: block.place.clone(),
            before: (kind != ChangeKind::Insert).then(|| block.text.clone()),
            after: after.map(str::to_string),
        });
    }

    fn claim(&self, index: usize) -> Result<(), EditError> {
        if self.replaced.contains_key(&index) || self.deleted.contains(&index) {
            return Err(EditError::Conflict(self.document.blocks[index].id.clone()));
        }
        Ok(())
    }

    fn replace(&mut self, index: usize, new: &str) -> Result<(), EditError> {
        self.claim(index)?;
        let document = self.document;
        let block = &document.blocks[index];
        let paragraph = &document.paragraphs[index];
        if block.text == new {
            return Ok(());
        }
        let (start, tail) = common(&block.text, new);
        let end = block.text.len() - tail;
        let middle = &new[start..new.len() - tail];
        check_text(middle)?;
        if start == end {
            self.insert_text(paragraph, &block.id, start, middle)?;
        } else {
            self.replace_range(paragraph, &block.id, (start, end), middle)?;
        }
        for lines in &paragraph.lines {
            self.splice(paragraph, *lines, String::new());
        }
        self.replaced.insert(index, new.to_string());
        self.change(ChangeKind::Replace, index, Some(new));
        Ok(())
    }

    fn replace_range(
        &mut self,
        paragraph: &Paragraph,
        id: &str,
        (start, end): (usize, usize),
        middle: &str,
    ) -> Result<(), EditError> {
        let touched = |unit: &Unit| unit.text.0 < end && unit.text.1 > start;
        let first = paragraph.units.iter().position(touched);
        let last = paragraph.units.iter().rposition(touched);
        let (Some(first), Some(last)) = (first, last) else {
            return Err(EditError::NoTextPlace(id.into()));
        };
        let units = &paragraph.units[first..=last];
        if units.iter().any(|unit| unit.tracked) {
            return Err(EditError::Tracked(id.into()));
        }
        if units
            .iter()
            .any(|unit| matches!(unit.kind, UnitKind::Object | UnitKind::Fence))
        {
            return Err(EditError::CrossesObject(id.into()));
        }
        let text = &self.document.blocks[self.document.positions[id]].text;
        for (position, unit) in units.iter().filter(|unit| touched(unit)).enumerate() {
            let before = &text[unit.text.0..start.max(unit.text.0)];
            let after = &text[end.min(unit.text.1)..unit.text.1];
            let new = if position == 0 { middle } else { "" };
            let raw = self.xml(paragraph, unit.xml);
            let kept = |part: &str| {
                if raw == text[unit.text.0..unit.text.1] {
                    part.to_string()
                } else {
                    escape(part)
                }
            };
            let output = kept(before) + &self.encode(paragraph, new) + &kept(after);
            self.splice(paragraph, unit.xml, output);
        }
        Ok(())
    }

    /// Puts text at a place where nothing is replaced. It takes the look of the text before it.
    fn insert_text(
        &mut self,
        paragraph: &Paragraph,
        id: &str,
        at: usize,
        new: &str,
    ) -> Result<(), EditError> {
        let is_text = |unit: &Unit| matches!(unit.kind, UnitKind::Text | UnitKind::Mark);
        let units = &paragraph.units;
        let inside = |unit: &&Unit| is_text(unit) && unit.text.0 < at && at < unit.text.1;
        let ends = |unit: &&Unit| is_text(unit) && unit.text.1 == at;
        let starts = |unit: &&Unit| is_text(unit) && unit.text.0 == at;
        let empty = |kind: UnitKind| {
            units
                .iter()
                .find(move |unit| unit.kind == kind && unit.text.0 == at && !unit.tracked)
        };
        let free = |unit: &&Unit| !unit.tracked;
        if let Some(unit) = units.iter().find(inside) {
            if unit.tracked {
                return Err(EditError::Tracked(id.into()));
            }
            let text = &self.document.blocks[self.document.positions[id]].text;
            let raw = self.xml(paragraph, unit.xml);
            let whole = &text[unit.text.0..unit.text.1];
            let (before, after) = whole.split_at(at - unit.text.0);
            let new = self.encode(paragraph, new);
            if raw == whole {
                let place = unit.xml.0 + before.len();
                self.splice(paragraph, (place, place), new);
            } else {
                let output = escape(before) + &new + &escape(after);
                self.splice(paragraph, unit.xml, output);
            }
            return Ok(());
        }
        let encoded = self.encode(paragraph, new);
        let prefix = self.prefix(paragraph);
        let element = format!("<{prefix}t>{encoded}</{prefix}t>");
        let (range, output) = if let Some(unit) = units.iter().filter(free).find(ends) {
            ((unit.xml.1, unit.xml.1), encoded)
        } else if let Some(unit) = units.iter().filter(free).find(starts) {
            ((unit.xml.0, unit.xml.0), encoded)
        } else if let Some(unit) = empty(UnitKind::OpenText) {
            (unit.xml, encoded)
        } else if let Some(unit) = empty(UnitKind::EmptyText) {
            let tag = self.xml(paragraph, unit.xml);
            let open = tag.trim_end_matches("/>").trim_end();
            (unit.xml, format!("{open}>{encoded}</{prefix}t>"))
        } else if let Some(unit) = empty(UnitKind::EmptyRun) {
            let tag = self.xml(paragraph, unit.xml);
            let open = tag.trim_end_matches("/>").trim_end();
            (unit.xml, format!("{open}>{element}</{prefix}run>"))
        } else if let Some(unit) = empty(UnitKind::RunEnd) {
            (unit.xml, element)
        } else if let Some(unit) = empty(UnitKind::Object) {
            ((unit.xml.0, unit.xml.0), element)
        } else if units
            .iter()
            .any(|unit| unit.tracked && unit.text.0 <= at && at <= unit.text.1)
        {
            return Err(EditError::Tracked(id.into()));
        } else {
            return Err(EditError::NoTextPlace(id.into()));
        };
        self.splice(paragraph, range, output);
        Ok(())
    }

    fn insert(&mut self, index: usize, position: Position, text: &str) -> Result<(), EditError> {
        check_text(text)?;
        let document = self.document;
        let block = &document.blocks[index];
        let paragraph = &document.paragraphs[index];
        let (at, tracked) = match position {
            Position::Before => (paragraph.range.0, paragraph.tracked_edge.0),
            Position::After => (paragraph.range.1, paragraph.tracked_edge.1),
        };
        if tracked {
            return Err(EditError::Tracked(block.id.clone()));
        }
        let run = paragraph
            .run
            .ok_or_else(|| EditError::NoTextPlace(block.id.clone()))?;
        let prefix = self.prefix(paragraph);
        let tag = opening(&self.xml(paragraph, paragraph.tag), true)?;
        let run = opening(&self.xml(paragraph, run), false)?;
        let text_xml = if text.is_empty() {
            format!("<{prefix}t/>")
        } else {
            format!("<{prefix}t>{}</{prefix}t>", self.encode(paragraph, text))
        };
        let xml = format!("{tag}{run}{text_xml}</{prefix}run></{prefix}p>");
        self.splice(paragraph, (at, at), xml);
        self.inserted.push(((paragraph.part, at), text.to_string()));
        self.change(ChangeKind::Insert, index, Some(text));
        Ok(())
    }

    fn delete(&mut self, index: usize) -> Result<(), EditError> {
        self.claim(index)?;
        let document = self.document;
        let paragraph = &document.paragraphs[index];
        let id = &document.blocks[index].id;
        if paragraph.tracked_edge.0 || paragraph.tracked_edge.1 {
            return Err(EditError::Tracked(id.clone()));
        }
        if paragraph
            .units
            .iter()
            .any(|unit| matches!(unit.kind, UnitKind::Object | UnitKind::Fence))
        {
            return Err(EditError::NotRemovable(id.clone()));
        }
        self.splice(paragraph, paragraph.range, String::new());
        self.deleted.insert(index);
        self.change(ChangeKind::Delete, index, None);
        Ok(())
    }

    fn set_cell(
        &mut self,
        (table, row, col): (usize, u32, u32),
        expected: &str,
        text: &str,
    ) -> Result<(), EditError> {
        let document = self.document;
        let cell = document
            .tables
            .get(table)
            .and_then(|grid| {
                grid.cells
                    .iter()
                    .find(|cell| (cell.row, cell.col) == (row, col))
            })
            .filter(|cell| !cell.blocks.is_empty())
            .ok_or(EditError::UnknownCell { table, row, col })?;
        if document.text_of(&cell.blocks) != expected {
            return Err(EditError::Stale(cell.blocks[0].clone()));
        }
        let blocks: Vec<usize> = cell
            .blocks
            .iter()
            .map(|id| document.positions[id])
            .collect();
        let broken = blocks
            .iter()
            .any(|index| document.blocks[*index].text.contains('\n'));
        if broken {
            return match blocks.as_slice() {
                [only] => self.replace(*only, text),
                _ => Err(EditError::AmbiguousCell),
            };
        }
        let lines: Vec<&str> = text.split('\n').collect();
        for (index, line) in blocks.iter().zip(&lines) {
            self.replace(*index, line)?;
        }
        for index in blocks.iter().skip(lines.len()) {
            self.delete(*index)?;
        }
        for line in lines.iter().skip(blocks.len()) {
            self.insert(blocks[blocks.len() - 1], Position::After, line)?;
        }
        Ok(())
    }

    /// Every element that holds paragraphs must keep one.
    fn check_containers(&self) -> Result<(), EditError> {
        let paragraphs = &self.document.paragraphs;
        let container = |index: usize| (paragraphs[index].part, paragraphs[index].container);
        let touched: HashSet<(usize, usize)> =
            self.deleted.iter().map(|index| container(*index)).collect();
        let kept: HashSet<(usize, usize)> = (0..paragraphs.len())
            .filter(|index| !self.deleted.contains(index))
            .map(container)
            .collect();
        for index in &self.deleted {
            let place = container(*index);
            if touched.contains(&place) && !kept.contains(&place) {
                let id = self.document.blocks[*index].id.clone();
                return Err(EditError::NotRemovable(id));
            }
        }
        Ok(())
    }

    /// The new XML of each changed part.
    fn parts(&mut self) -> Result<BTreeMap<usize, Vec<u8>>, EditError> {
        self.splices
            .sort_by_key(|splice| (splice.part, splice.range.0, splice.range.1));
        let mut output = BTreeMap::new();
        for splices in self.splices.chunk_by(|left, right| left.part == right.part) {
            let part = splices[0].part;
            let xml = &self.document.parts[part].xml;
            let mut new = Vec::with_capacity(xml.len());
            let mut at = 0;
            for splice in splices {
                let kept = xml.get(at..splice.range.0).ok_or(EditError::OtherResult)?;
                new.extend_from_slice(kept);
                new.extend_from_slice(splice.text.as_bytes());
                at = splice.range.1;
            }
            new.extend_from_slice(&xml[at..]);
            output.insert(part, new);
        }
        Ok(output)
    }

    /// The texts that all paragraphs must have afterwards.
    fn expected(&self) -> Vec<String> {
        let document = self.document;
        let old = document.blocks.iter().enumerate();
        let mut texts: Vec<((usize, usize), u8, &str)> = self
            .inserted
            .iter()
            .map(|(at, text)| (*at, 0, text.as_str()))
            .collect();
        texts.extend(old.filter(|(index, _)| !self.deleted.contains(index)).map(
            |(index, block)| {
                let paragraph = &document.paragraphs[index];
                let text = self.replaced.get(&index).unwrap_or(&block.text);
                ((paragraph.part, paragraph.range.0), 1, text.as_str())
            },
        ));
        texts.sort_by_key(|(at, order, _)| (*at, *order));
        texts
            .into_iter()
            .map(|(_, _, text)| text.to_string())
            .collect()
    }
}

/// A start tag to copy. Page breaks, numbers of tracked changes and identities are not copied.
fn opening(tag: &str, is_paragraph: bool) -> Result<String, EditError> {
    let body = tag
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim_end();
    let element = quick_xml::events::BytesStart::from_content(
        body,
        body.find(char::is_whitespace).unwrap_or(body.len()),
    );
    let mut output = format!("<{}", element.name().as_ref());
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|_| ParseError::Xml)?;
        let name: &str = attribute.key.as_ref();
        let value: &str = &attribute.value;
        let value = match name {
            "paraTcId" | "charTcId" => continue,
            "id" | "pageBreak" | "columnBreak" | "merged" if is_paragraph => "0",
            _ => value,
        };
        output.push_str(&format!(" {name}=\"{}\"", value.replace('"', "&quot;")));
    }
    output.push('>');
    Ok(output)
}

impl HwpxDocument {
    fn plan(&self, patches: &[BlockPatch]) -> Result<(HwpxProposal, Vec<u8>), EditError> {
        let mut plan = Plan {
            document: self,
            splices: Vec::new(),
            changes: Vec::new(),
            replaced: HashMap::new(),
            deleted: HashSet::new(),
            inserted: Vec::new(),
        };
        for patch in patches {
            match patch {
                BlockPatch::ReplaceText {
                    block,
                    expected,
                    text,
                } => {
                    let index = plan.find(block, expected)?;
                    plan.replace(index, text)?;
                }
                BlockPatch::InsertParagraph {
                    block,
                    position,
                    expected,
                    text,
                } => {
                    let index = plan.find(block, expected)?;
                    plan.insert(index, *position, text)?;
                }
                BlockPatch::DeleteParagraph { block, expected } => {
                    let index = plan.find(block, expected)?;
                    plan.delete(index)?;
                }
                BlockPatch::SetCellText {
                    table,
                    row,
                    col,
                    expected,
                    text,
                } => plan.set_cell((*table, *row, *col), expected, text)?,
            }
        }
        plan.check_containers()?;
        let parts = plan.parts()?;
        let changed: Vec<ChangedPart> = parts
            .iter()
            .map(|(index, xml)| ChangedPart {
                name: self.parts[*index].name.clone(),
                before_sha256: sha256_bytes(&self.parts[*index].xml),
                after_sha256: sha256_bytes(xml),
            })
            .collect();
        let bytes = if parts.is_empty() {
            self.bytes.clone()
        } else {
            let parts: HashMap<&str, &[u8]> = parts
                .iter()
                .map(|(index, xml)| (self.parts[*index].name.as_str(), xml.as_slice()))
                .collect();
            rewrite::package(&self.bytes, &parts)?
        };
        self.check(&plan, &bytes)?;
        let mut notes = Vec::new();
        if !changed.is_empty() {
            notes.extend(
                self.names
                    .iter()
                    .filter(|name| name.starts_with("Preview/") && !name.ends_with('/'))
                    .map(|name| ProposalNote::StalePreview { part: name.clone() }),
            );
            if !self.changes.is_empty() {
                notes.push(ProposalNote::NotTracked);
            }
        }
        let proposal = HwpxProposal {
            base_sha256: self.sha256.clone(),
            patches: patches.to_vec(),
            changes: plan.changes,
            parts: changed,
            notes,
        };
        Ok((proposal, bytes))
    }

    /// Reads the result again: the changed paragraphs must have the new text and everything
    /// else the old one.
    fn check(&self, plan: &Plan<'_>, bytes: &[u8]) -> Result<(), EditError> {
        let result = Self::open(bytes)?;
        let texts = result.blocks.iter().map(|block| &block.text);
        let same_shape = result.names == self.names
            && result.tables.len() == self.tables.len()
            && result.stories.len() == self.stories.len()
            && result.changes.len() == self.changes.len();
        if same_shape && texts.eq(plan.expected().iter()) {
            Ok(())
        } else {
            Err(EditError::OtherResult)
        }
    }

    /// Works out what patches would do, without changing anything.
    ///
    /// The proposal can be stored and reviewed. All patches address the paragraphs of this
    /// document, not of a result in between.
    pub fn propose(&self, patches: &[BlockPatch]) -> Result<HwpxProposal, EditError> {
        self.plan(patches).map(|(proposal, _)| proposal)
    }

    /// Applies a proposal and gives the new file.
    ///
    /// Refuses another document than the one the proposal was made for, and a proposal whose
    /// patches do not give exactly the reviewed changes.
    pub fn apply(&self, proposal: &HwpxProposal) -> Result<Vec<u8>, EditError> {
        if proposal.base_sha256 != self.sha256 {
            return Err(EditError::OtherDocument);
        }
        let (again, bytes) = self.plan(&proposal.patches)?;
        if again == *proposal {
            Ok(bytes)
        } else {
            Err(EditError::OtherResult)
        }
    }
}

impl HwpxProposal {
    /// A hash of the whole proposal, which an approval can be bound to.
    pub fn sha256(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self).map(|text| sha256_text(&text))
    }
}
