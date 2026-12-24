use std::collections::HashSet;

use lattice_base::runtime::sha256_bytes;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use super::super::ooxml::attribute;
use super::super::ParseError;
use super::model::{
    Anchor, Block, BlockPlace, HwpxCell, HwpxGrid, Story, StoryKind, TextRange, TrackedChange,
    TrackedKind,
};

const MAX_DEPTH: usize = 128;

/// Stands for an object in the text of a paragraph.
pub(super) const OBJECT: char = '\u{FFFC}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnitKind {
    Text,
    /// An element inside a text element that stands for one character, such as a line break.
    Mark,
    /// An object that stands for one character. An edit must not cross it.
    Object,
    /// Something without a character that an edit must not cross, such as a bookmark.
    Fence,
    /// The inside of an empty text element that has an end tag.
    OpenText,
    /// An empty text element without an end tag.
    EmptyText,
    /// An empty run without an end tag.
    EmptyRun,
    /// The end of a run without a text element.
    RunEnd,
}

/// A piece of a paragraph with its place in the text and in the XML.
#[derive(Debug, Clone, Copy)]
pub(super) struct Unit {
    pub kind: UnitKind,
    pub text: (usize, usize),
    pub xml: (usize, usize),
    /// Inside of a tracked change.
    pub tracked: bool,
}

/// What an edit has to know about a paragraph.
#[derive(Debug, Default)]
pub(super) struct Paragraph {
    pub part: usize,
    pub range: (usize, usize),
    /// The start tags of the paragraph and of its first run.
    pub tag: (usize, usize),
    pub run: Option<(usize, usize)>,
    pub units: Vec<Unit>,
    /// Stored line positions, which are wrong once the text changes.
    pub lines: Vec<(usize, usize)>,
    /// Where the element around the paragraph starts.
    pub container: usize,
    /// A tracked change is open where the paragraph starts or ends.
    pub tracked_edge: (bool, bool),
}

/// What an open element means for the paragraphs inside it.
enum Role {
    Other,
    /// A direct child of a run that has not shown yet what it is.
    Control(usize),
    Paragraph(usize),
    Run {
        has_text: bool,
    },
    /// A text element and whether something was in it.
    Text(bool),
    Lines(usize),
    Table(usize),
    Place(BlockPlace),
}

struct Open {
    name: String,
    start: usize,
    role: Role,
}

#[derive(Default)]
struct Grid {
    rows: u32,
    next_col: u32,
    taken: HashSet<(u32, u32)>,
}

#[derive(Default)]
pub(super) struct Scan {
    pub blocks: Vec<Block>,
    pub paragraphs: Vec<Paragraph>,
    pub tables: Vec<HwpxGrid>,
    pub stories: Vec<Story>,
    pub changes: Vec<TrackedChange>,
    part: usize,
    stem: String,
    first: usize,
    stack: Vec<Open>,
    /// The paragraphs that are open, the innermost last.
    current: Vec<usize>,
    places: Vec<BlockPlace>,
    grids: Vec<(usize, Grid)>,
    /// Changes whose end mark has not come yet.
    active: Vec<usize>,
}

fn position(reader: &Reader<&[u8]>) -> Result<usize, ParseError> {
    usize::try_from(reader.buffer_position()).map_err(|_| ParseError::Limit)
}

fn number(tag: &BytesStart<'_>, name: &str) -> Result<Option<u32>, ParseError> {
    Ok(attribute(tag, name)?.and_then(|value| value.trim().parse().ok()))
}

/// The character that an element inside a text element stands for.
fn mark(name: &str) -> Option<&'static str> {
    match name {
        "lineBreak" => Some("\n"),
        "tab" => Some("\t"),
        "nbSpace" => Some("\u{A0}"),
        "fwSpace" => Some("\u{2007}"),
        "hypen" | "hyphen" => Some("\u{2011}"),
        _ => None,
    }
}

/// Children of a control that a reader sees in the line.
fn is_visible(name: &str) -> bool {
    matches!(name, "footNote" | "endNote" | "autoNum")
}

impl Scan {
    pub fn part(&mut self, index: usize, name: &str, xml: &[u8]) -> Result<(), ParseError> {
        self.part = index;
        self.stem = name
            .rsplit('/')
            .next()
            .and_then(|file| file.rsplit_once('.'))
            .map_or(name, |(stem, _)| stem)
            .to_string();
        self.first = self.blocks.len();
        let mut reader = Reader::from_reader(xml);
        let mut seen_root = false;
        loop {
            let start = position(&reader)?;
            let event = reader.read_event().map_err(|_| ParseError::Xml)?;
            let end = position(&reader)?;
            match &event {
                Event::Start(tag) | Event::Empty(tag) => {
                    if xml.get(start) != Some(&b'<') {
                        return Err(ParseError::Xml);
                    }
                    let local = tag.local_name();
                    if self.stack.is_empty() {
                        if seen_root || !matches!(local.as_ref(), "sec" | "masterPage") {
                            return Err(ParseError::Xml);
                        }
                        seen_root = true;
                    }
                    if self.stack.len() >= MAX_DEPTH {
                        return Err(ParseError::Limit);
                    }
                    let is_empty = matches!(event, Event::Empty(_));
                    self.start(tag, (start, end), is_empty)?;
                    if is_empty {
                        self.end((end, end), xml, true);
                    }
                }
                Event::End(_) => self.end((start, end), xml, false),
                Event::Text(text) => {
                    let text = text.xml10_content();
                    if self.stack.is_empty() && !text.trim().is_empty() {
                        return Err(ParseError::Xml);
                    }
                    self.text(&text, (start, end));
                }
                Event::CData(text) => self.text(&text.xml10_content(), (start, end)),
                Event::GeneralRef(reference) => {
                    if let Some(ch) = reference.resolve_char_ref().map_err(|_| ParseError::Xml)? {
                        self.text(ch.encode_utf8(&mut [0; 4]), (start, end));
                    } else {
                        let text = quick_xml::escape::resolve_predefined_entity(reference.as_ref())
                            .ok_or(ParseError::Xml)?;
                        self.text(text, (start, end));
                    }
                }
                Event::Eof if seen_root && self.stack.is_empty() => break,
                Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
                _ => return Err(ParseError::Xml),
            }
        }
        self.active.clear();
        Ok(())
    }

    /// Adds a piece to the innermost open paragraph.
    fn unit(&mut self, kind: UnitKind, text: &str, xml: (usize, usize)) {
        let Some(index) = self.current.last().copied() else {
            return;
        };
        let block = &mut self.blocks[index];
        let start = block.text.len();
        block.text.push_str(text);
        self.paragraphs[index].units.push(Unit {
            kind,
            text: (start, block.text.len()),
            xml,
            tracked: !self.active.is_empty(),
        });
    }

    fn text(&mut self, text: &str, xml: (usize, usize)) {
        if let Some(Open {
            role: Role::Text(filled),
            ..
        }) = self.stack.last_mut()
        {
            if !text.is_empty() {
                *filled = true;
                self.unit(UnitKind::Text, text, xml);
            }
        }
    }

    /// The place in the text where the innermost paragraph has come to.
    fn here(&self) -> Option<Anchor> {
        let block = &self.blocks[*self.current.last()?];
        Some(Anchor {
            block: block.id.clone(),
            offset: block.text.len(),
        })
    }

    fn start(
        &mut self,
        tag: &BytesStart<'_>,
        xml: (usize, usize),
        is_empty: bool,
    ) -> Result<(), ParseError> {
        let local = tag.local_name();
        let name = local.as_ref();
        let parent = self.stack.len().checked_sub(1);
        let role = match parent.map(|at| &mut self.stack[at].role) {
            None if name == "masterPage" => self.story(StoryKind::MasterPage, tag, None)?,
            Some(Role::Paragraph(index)) if name == "run" => {
                let paragraph = &mut self.paragraphs[*index];
                paragraph.run.get_or_insert(xml);
                if is_empty {
                    self.unit(UnitKind::EmptyRun, "", xml);
                }
                // WHY: an empty run has no end where text could be put.
                Role::Run { has_text: is_empty }
            }
            Some(Role::Paragraph(_)) if name == "linesegarray" => Role::Lines(xml.0),
            Some(Role::Run { has_text }) => {
                if name == "t" {
                    *has_text = true;
                    if is_empty {
                        self.unit(UnitKind::EmptyText, "", xml);
                    }
                    Role::Text(is_empty)
                } else if name == "ctrl" {
                    Role::Control(xml.0)
                } else if matches!(name, "secPr" | "markpenBegin" | "markpenEnd") {
                    self.unit(UnitKind::Fence, "", xml);
                    Role::Other
                } else {
                    self.unit(UnitKind::Object, OBJECT.encode_utf8(&mut [0; 4]), xml);
                    self.object(name)
                }
            }
            Some(Role::Text(filled)) => {
                *filled = true;
                self.inline(name, tag, xml)?;
                Role::Other
            }
            Some(Role::Control(from)) => {
                let from = *from;
                if let Some(at) = parent {
                    self.stack[at].role = Role::Other;
                }
                let anchor = self.here();
                if let (Some(BlockPlace::Story { story }), "autoNum") = (self.places.last(), name) {
                    let story = &mut self.stories[*story];
                    story.number = story.number.or(number(tag, "num")?);
                }
                if is_visible(name) {
                    self.unit(
                        UnitKind::Object,
                        OBJECT.encode_utf8(&mut [0; 4]),
                        (from, xml.1),
                    );
                } else {
                    self.unit(UnitKind::Fence, "", (from, xml.1));
                }
                let kind = match name {
                    "header" => Some(StoryKind::Header),
                    "footer" => Some(StoryKind::Footer),
                    "footNote" => Some(StoryKind::Footnote),
                    "endNote" => Some(StoryKind::Endnote),
                    "hiddenComment" => Some(StoryKind::HiddenComment),
                    _ => None,
                };
                match kind {
                    Some(kind) => self.story(kind, tag, anchor)?,
                    None => Role::Other,
                }
            }
            _ if name == "p" => self.paragraph(xml),
            _ if name == "tbl" => self.object(name),
            _ => self.part_of_table(name, tag)?,
        };
        if let Role::Place(place) = &role {
            self.places.push(place.clone());
        }
        self.stack.push(Open {
            name: name.to_string(),
            start: xml.0,
            role,
        });
        Ok(())
    }

    fn story(
        &mut self,
        kind: StoryKind,
        tag: &BytesStart<'_>,
        anchor: Option<Anchor>,
    ) -> Result<Role, ParseError> {
        let story = self.stories.len();
        self.stories.push(Story {
            kind,
            anchor,
            number: number(tag, "number")?,
            pages: attribute(tag, "applyPageType")?,
            blocks: Vec::new(),
        });
        Ok(Role::Place(BlockPlace::Story { story }))
    }

    /// A table or another object that can hold paragraphs.
    fn object(&mut self, name: &str) -> Role {
        if name != "tbl" {
            return Role::Other;
        }
        let table = self.tables.len();
        self.tables.push(HwpxGrid {
            block: self.here().map(|anchor| anchor.block),
            ..HwpxGrid::default()
        });
        self.grids.push((table, Grid::default()));
        Role::Table(table)
    }

    fn paragraph(&mut self, xml: (usize, usize)) -> Role {
        let index = self.blocks.len();
        let id = format!("{}:{}", self.stem, index - self.first);
        let place = self.places.last().cloned().unwrap_or(BlockPlace::Body);
        match &place {
            BlockPlace::Cell { table, .. } => {
                if let Some(cell) = self.tables[*table].cells.last_mut() {
                    cell.blocks.push(id.clone());
                }
            }
            BlockPlace::Caption { table: Some(table) } => {
                self.tables[*table].caption.push(id.clone());
            }
            BlockPlace::Story { story } => self.stories[*story].blocks.push(id.clone()),
            _ => {}
        }
        self.blocks.push(Block {
            id,
            place,
            parent: self.here().map(|anchor| anchor.block),
            text: String::new(),
            sha256: String::new(),
        });
        self.paragraphs.push(Paragraph {
            part: self.part,
            range: (xml.0, xml.1),
            tag: xml,
            container: self.stack.last().map_or(0, |open| open.start),
            tracked_edge: (!self.active.is_empty(), false),
            ..Paragraph::default()
        });
        self.current.push(index);
        Role::Paragraph(index)
    }

    fn part_of_table(&mut self, name: &str, tag: &BytesStart<'_>) -> Result<Role, ParseError> {
        let in_table = matches!(
            self.stack.last().map(|open| &open.role),
            Some(Role::Table(_))
        );
        let in_cell = matches!(
            self.stack.last().map(|open| &open.role),
            Some(Role::Place(_))
        ) && self.stack.last().is_some_and(|open| open.name == "tc");
        match name {
            "caption" => {
                let table = match self.stack.last().map(|open| &open.role) {
                    Some(Role::Table(table)) => Some(*table),
                    _ => None,
                };
                return Ok(Role::Place(BlockPlace::Caption { table }));
            }
            "drawText" => return Ok(Role::Place(BlockPlace::TextBox)),
            _ => {}
        }
        let Some((table, grid)) = self.grids.last_mut() else {
            return Ok(Role::Other);
        };
        let table = *table;
        match name {
            "tr" if in_table => {
                grid.rows += 1;
                grid.next_col = 0;
            }
            "tc" => {
                let row = grid.rows.saturating_sub(1);
                let mut col = grid.next_col;
                while grid.taken.contains(&(row, col)) {
                    col += 1;
                }
                self.tables[table].cells.push(HwpxCell {
                    row,
                    col,
                    row_span: 1,
                    col_span: 1,
                    header: matches!(attribute(tag, "header")?.as_deref(), Some("1" | "true")),
                    blocks: Vec::new(),
                });
                return Ok(Role::Place(BlockPlace::Cell { table, row, col }));
            }
            _ => {}
        }
        if let Some(cell) = self.tables[table].cells.last_mut().filter(|_| in_cell) {
            match name {
                "cellAddr" => {
                    cell.row = number(tag, "rowAddr")?.unwrap_or(cell.row);
                    cell.col = number(tag, "colAddr")?.unwrap_or(cell.col);
                }
                "cellSpan" => {
                    cell.row_span = number(tag, "rowSpan")?.unwrap_or(1).max(1);
                    cell.col_span = number(tag, "colSpan")?.unwrap_or(1).max(1);
                }
                _ => {}
            }
        }
        Ok(Role::Other)
    }

    /// Reads an element inside of a text element.
    fn inline(
        &mut self,
        name: &str,
        tag: &BytesStart<'_>,
        xml: (usize, usize),
    ) -> Result<(), ParseError> {
        if let Some(text) = mark(name) {
            self.unit(UnitKind::Mark, text, xml);
            return Ok(());
        }
        let (kind, begins) = match name {
            "insertBegin" => (TrackedKind::Insert, true),
            "deleteBegin" => (TrackedKind::Delete, true),
            "insertEnd" => (TrackedKind::Insert, false),
            "deleteEnd" => (TrackedKind::Delete, false),
            "markpenBegin" | "markpenEnd" | "titleMark" => {
                self.unit(UnitKind::Fence, "", xml);
                return Ok(());
            }
            _ => {
                self.unit(UnitKind::Object, OBJECT.encode_utf8(&mut [0; 4]), xml);
                return Ok(());
            }
        };
        let id = attribute(tag, "Id")?;
        if begins {
            self.unit(UnitKind::Fence, "", xml);
            let index = self.changes.len();
            self.changes.push(TrackedChange {
                kind,
                mark: id,
                entry: attribute(tag, "TcId")?,
                author: None,
                date: None,
                closed: false,
                ranges: Vec::new(),
            });
            self.open_range(index);
            self.active.push(index);
        } else {
            let of_kind = |index: &&usize| self.changes[**index].kind == kind;
            let found = self
                .active
                .iter()
                .rev()
                .filter(of_kind)
                .find(|index| self.changes[**index].mark == id)
                .or_else(|| self.active.iter().rev().find(of_kind))
                .copied();
            if let Some(index) = found {
                self.close_range(index);
                self.changes[index].closed = true;
                self.active.retain(|open| *open != index);
            }
            self.unit(UnitKind::Fence, "", xml);
        }
        Ok(())
    }

    fn open_range(&mut self, change: usize) {
        if let Some(anchor) = self.here() {
            self.changes[change].ranges.push(TextRange {
                block: anchor.block,
                start: anchor.offset,
                end: anchor.offset,
            });
        }
    }

    /// Ends the range of a change in the innermost paragraph.
    fn close_range(&mut self, change: usize) {
        let Some(anchor) = self.here() else {
            return;
        };
        let ranges = &mut self.changes[change].ranges;
        match ranges
            .first_mut()
            .filter(|range| range.block == anchor.block)
        {
            Some(range) => range.end = anchor.offset,
            // WHY: the change began in an earlier paragraph, so it covers this one from its start.
            None => ranges.push(TextRange {
                block: anchor.block,
                start: 0,
                end: anchor.offset,
            }),
        }
    }

    fn end(&mut self, xml: (usize, usize), bytes: &[u8], is_empty: bool) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        match open.role {
            Role::Place(place) => {
                self.places.pop();
                if let BlockPlace::Cell { table, .. } = place {
                    self.end_cell(table, &place);
                }
            }
            Role::Table(_) => {
                self.grids.pop();
            }
            Role::Text(false) if !is_empty => {
                self.unit(UnitKind::OpenText, "", (xml.0, xml.0));
            }
            Role::Run { has_text: false } if !is_empty => {
                self.unit(UnitKind::RunEnd, "", (xml.0, xml.0));
            }
            Role::Control(from) => self.unit(UnitKind::Fence, "", (from, xml.1)),
            Role::Lines(from) => {
                if let Some(index) = self.current.last() {
                    self.paragraphs[*index].lines.push((from, xml.1));
                }
            }
            Role::Paragraph(index) => {
                for change in self.active.clone() {
                    self.close_range(change);
                }
                let paragraph = &mut self.paragraphs[index];
                paragraph.range.1 = xml.1;
                paragraph.tracked_edge.1 = !self.active.is_empty();
                self.blocks[index].sha256 =
                    sha256_bytes(&bytes[paragraph.range.0..paragraph.range.1]);
                self.current.pop();
            }
            _ => {}
        }
    }

    /// Settles the address of a cell, which its paragraphs come before in the XML.
    fn end_cell(&mut self, table: usize, stated: &BlockPlace) {
        let Some((_, grid)) = self.grids.last_mut() else {
            return;
        };
        let Some(cell) = self.tables[table].cells.last() else {
            return;
        };
        grid.next_col = cell.col.saturating_add(cell.col_span);
        // WHY: only cells without an address need this, and a span may be made up.
        if cell.row_span > 1 && u64::from(cell.row_span) * u64::from(cell.col_span) < 10_000 {
            for row in 1..cell.row_span {
                for col in 0..cell.col_span {
                    let at = (cell.row.saturating_add(row), cell.col.saturating_add(col));
                    grid.taken.insert(at);
                }
            }
        }
        let (row, col) = (cell.row, cell.col);
        let Some(first) = cell.blocks.first() else {
            return;
        };
        for block in self.blocks[self.first..].iter_mut().rev() {
            if block.place == *stated {
                block.place = BlockPlace::Cell { table, row, col };
            }
            if block.id == *first {
                break;
            }
        }
    }
}
