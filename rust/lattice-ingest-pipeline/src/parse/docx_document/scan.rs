//! Finds the paragraphs of a part and the byte places of their runs.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use super::super::ooxml::attribute;
use super::super::ParseError;
use super::AUTHOR;

pub(super) const OBJECT: char = '\u{FFFC}';
const MAX_DEPTH: usize = 128;

pub(super) type Range = (usize, usize);

/// Whose tracked insertion something is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Track {
    None,
    /// An insertion of this editor, which it may take back without a trace.
    Own,
    Other,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ItemKind {
    Text,
    /// A tab or a line break, which can be deleted like text.
    Sign,
    /// Something that takes no place in the text.
    Silent,
    Object,
}

/// One element of a run.
#[derive(Debug, Clone)]
pub(super) struct Item {
    pub kind: ItemKind,
    pub xml: Range,
    pub text: String,
}

#[derive(Debug, Clone)]
pub(super) struct Run {
    pub xml: Range,
    /// The end of the start tag.
    pub open: usize,
    /// The properties as they are written.
    pub properties: Option<Range>,
    /// The properties without a record of how they changed.
    pub look: String,
    pub track: Track,
    /// Whether the run belongs to a field, whose text Word works out again.
    pub field: bool,
    pub items: Vec<Item>,
}

/// The properties of a paragraph, taken apart to be written again.
#[derive(Debug, Clone, Default)]
pub(super) struct Properties {
    pub xml: Range,
    pub open: usize,
    pub empty: bool,
    /// All that a new paragraph beside this one takes over.
    pub look: String,
    /// The look of the paragraph mark, which text in an empty paragraph takes over.
    pub mark_look: String,
    /// The properties of the paragraph mark: the whole element and the end of its start tag.
    pub mark: Option<(Range, usize)>,
    /// Where the properties of a paragraph mark belong if there are none.
    pub mark_place: usize,
    pub section: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Paragraph {
    pub part: usize,
    pub xml: Range,
    pub open: usize,
    /// Where the end tag starts.
    pub close: usize,
    pub properties: Option<Properties>,
    /// Whether the end of the paragraph is itself a tracked change.
    pub mark: Track,
    pub runs: Vec<Run>,
    /// The element around the paragraph, by its place.
    pub container: usize,
}

impl Paragraph {
    pub fn text(&self) -> String {
        self.runs
            .iter()
            .filter(|run| run.track != Track::Deleted)
            .flat_map(|run| &run.items)
            .map(|item| item.text.as_str())
            .collect()
    }
}

pub(super) struct Found {
    pub paragraphs: Vec<Paragraph>,
    pub original: String,
    pub last_mark: u32,
}

struct Open {
    name: String,
    start: usize,
    open: usize,
}

#[derive(Default)]
struct Scan {
    part: usize,
    stack: Vec<Open>,
    paragraphs: Vec<Paragraph>,
    /// The paragraph that is read, and its depth.
    paragraph: Option<(usize, Paragraph)>,
    run: Option<(usize, Run)>,
    tracks: Vec<(usize, Track)>,
    fields: usize,
    /// The depth of an element whose inside is of no interest.
    skipped: Option<usize>,
    /// The depth of the text element that is read.
    text: Option<(usize, String)>,
    original: String,
    last_mark: u32,
}

fn position(reader: &Reader<&[u8]>) -> Result<usize, ParseError> {
    usize::try_from(reader.buffer_position()).map_err(|_| ParseError::Limit)
}

fn slice(xml: &[u8], range: Range) -> &str {
    std::str::from_utf8(&xml[range.0..range.1]).unwrap_or_default()
}

/// Whether the start tag that ends at `open` also ends its element.
pub(super) fn is_empty(xml: &[u8], open: usize) -> bool {
    xml[..open].ends_with(b"/>")
}

fn track_of(name: &str, tag: &BytesStart<'_>) -> Result<Track, ParseError> {
    Ok(match name {
        "del" | "moveFrom" => Track::Deleted,
        "ins" if attribute(tag, "w:author")?.as_deref() == Some(AUTHOR) => Track::Own,
        _ => Track::Other,
    })
}

impl Scan {
    fn parent(&self) -> &str {
        self.stack.last().map_or("", |open| open.name.as_str())
    }

    fn start(&mut self, name: &str, tag: &BytesStart<'_>, place: Range) -> Result<(), ParseError> {
        let depth = self.stack.len() + 1;
        if depth > MAX_DEPTH {
            return Err(ParseError::Limit);
        }
        if let Some(number) = attribute(tag, "w:id")?.and_then(|id| id.parse::<u32>().ok()) {
            self.last_mark = self.last_mark.max(number);
        }
        if self.skipped.is_none() {
            self.enter(name, tag, place, depth)?;
        }
        self.stack.push(Open {
            name: name.to_string(),
            start: place.0,
            open: place.1,
        });
        Ok(())
    }

    fn enter(
        &mut self,
        name: &str,
        tag: &BytesStart<'_>,
        place: Range,
        depth: usize,
    ) -> Result<(), ParseError> {
        let in_properties = self.stack.iter().any(|open| open.name == "pPr");
        let container = self.stack.last().map_or(0, |open| open.start);
        let parent = self.parent().to_string();
        let Some((_, paragraph)) = self.paragraph.as_mut() else {
            match name {
                "p" => {
                    self.paragraph = Some((
                        depth,
                        Paragraph {
                            part: self.part,
                            xml: place,
                            open: place.1,
                            close: place.1,
                            properties: None,
                            mark: Track::None,
                            runs: Vec::new(),
                            container,
                        },
                    ));
                }
                "" | "del" | "moveFrom" => self.skipped = Some(depth),
                _ => {}
            }
            return Ok(());
        };
        if in_properties {
            if parent == "rPr" && matches!(name, "ins" | "del" | "moveFrom" | "moveTo") {
                paragraph.mark = match (paragraph.mark, track_of(name, tag)?) {
                    (Track::Deleted, _) | (_, Track::Deleted) => Track::Deleted,
                    (Track::Other, _) => Track::Other,
                    (_, found) => found,
                };
            }
            return Ok(());
        }
        match name {
            "pPr" => {}
            "ins" | "del" | "moveFrom" | "moveTo" if self.run.is_none() => {
                self.tracks.push((depth, track_of(name, tag)?));
            }
            "sdtPr" | "sdtEndPr" | "smartTagPr" if self.run.is_none() => self.skipped = Some(depth),
            "r" if self.run.is_none() => {
                self.run = Some((depth, self.new_run(place)));
            }
            _ if self.run.is_none() => {
                if name.is_empty() {
                    self.skipped = Some(depth);
                }
            }
            "t" | "delText" if parent == "r" => self.text = Some((depth, String::new())),
            "rPr" => {}
            "fldChar" => {
                let kind = attribute(tag, "w:fldCharType")?;
                match kind.as_deref() {
                    Some("begin") => self.fields += 1,
                    Some("end") => self.fields = self.fields.saturating_sub(1),
                    _ => {}
                }
                if let Some((_, run)) = self.run.as_mut() {
                    run.field = true;
                }
            }
            _ if parent == "r" => self.skipped = Some(depth),
            _ => {}
        }
        Ok(())
    }

    fn new_run(&self, place: Range) -> Run {
        let track = self
            .tracks
            .iter()
            .map(|(_, track)| *track)
            .reduce(|outer, inner| match (outer, inner) {
                (Track::Deleted, _) | (_, Track::Deleted) => Track::Deleted,
                (Track::Own, Track::Own) => Track::Own,
                _ => Track::Other,
            })
            .unwrap_or(Track::None);
        let simple = self.stack.iter().any(|open| open.name == "fldSimple");
        Run {
            xml: place,
            open: place.1,
            properties: None,
            look: String::new(),
            track,
            field: simple || self.fields > 0,
            items: Vec::new(),
        }
    }

    fn characters(&mut self, text: &str) {
        if let Some((depth, held)) = self.text.as_mut() {
            if *depth == self.stack.len() {
                held.push_str(text);
            }
        }
    }

    fn end(&mut self, xml: &[u8], place: Range) -> Result<(), ParseError> {
        let depth = self.stack.len();
        let Some(open) = self.stack.pop() else {
            return Err(ParseError::Xml);
        };
        let whole = (open.start, place.1);
        let skipped = self.skipped;
        if skipped == Some(depth) {
            self.skipped = None;
        }
        if skipped.is_some_and(|top| top < depth) {
            return Ok(());
        }
        if self.tracks.last().is_some_and(|(top, _)| *top == depth) {
            self.tracks.pop();
        }
        let parent = self.parent().to_string();
        if let Some((run_depth, run)) = self.run.as_mut() {
            if *run_depth == depth {
                run.xml.1 = place.1;
                self.finish_run();
            } else if *run_depth + 1 == depth {
                let text = self.text.take().map(|(_, text)| text);
                run.add(&open, whole, text, xml);
            } else if parent == "rPr" && *run_depth + 2 == depth && open.name != "rPrChange" {
                run.look.push_str(slice(xml, whole));
            }
            return Ok(());
        }
        if skipped == Some(depth) && open.name.is_empty() && self.paragraph.is_some() {
            let mut formula = self.new_run(whole);
            formula.add(&open, whole, None, xml);
            self.run = Some((depth, formula));
            self.finish_run();
            return Ok(());
        }
        if let Some((top, paragraph)) = self.paragraph.as_mut() {
            if *top == depth {
                paragraph.xml.1 = place.1;
                paragraph.close = place.0;
                self.finish_paragraph();
            } else {
                paragraph.add_property(&open, whole, (depth - *top, place), &parent, xml);
            }
        }
        Ok(())
    }

    fn finish_run(&mut self) {
        let (Some((_, run)), Some((_, paragraph))) = (self.run.take(), self.paragraph.as_mut())
        else {
            return;
        };
        if matches!(run.track, Track::None | Track::Deleted) {
            self.original
                .extend(run.items.iter().map(|item| item.text.as_str()));
        }
        paragraph.runs.push(run);
    }

    fn finish_paragraph(&mut self) {
        let Some((_, paragraph)) = self.paragraph.take() else {
            return;
        };
        if matches!(paragraph.mark, Track::None | Track::Deleted) {
            self.original.push('\n');
        }
        if paragraph.mark != Track::Deleted || !paragraph.text().is_empty() {
            self.paragraphs.push(paragraph);
        }
    }
}

impl Run {
    fn add(&mut self, open: &Open, whole: Range, text: Option<String>, xml: &[u8]) {
        let (kind, text) = match open.name.as_str() {
            "rPr" => {
                self.properties = Some(whole);
                return;
            }
            "t" | "delText" => (ItemKind::Text, text.unwrap_or_default()),
            "tab" => (ItemKind::Sign, "\t".into()),
            "br" if !slice(xml, whole).contains("w:type=") => (ItemKind::Sign, "\n".into()),
            "cr" => (ItemKind::Sign, "\n".into()),
            "noBreakHyphen" => (ItemKind::Sign, "\u{2011}".into()),
            "lastRenderedPageBreak" => (ItemKind::Silent, String::new()),
            _ => (ItemKind::Object, OBJECT.to_string()),
        };
        self.items.push(Item {
            kind,
            xml: whole,
            text,
        });
    }
}

impl Paragraph {
    fn add_property(
        &mut self,
        open: &Open,
        whole: Range,
        (level, close): (usize, Range),
        parent: &str,
        xml: &[u8],
    ) {
        let raw = slice(xml, whole);
        match (level, open.name.as_str()) {
            (1, "pPr") => {
                let mut held = self.properties.take().unwrap_or_default();
                held.xml = whole;
                held.open = open.open;
                held.empty = is_empty(xml, open.open);
                if held.mark_place == 0 {
                    held.mark_place = if held.empty { open.open } else { close.0 };
                }
                self.properties = Some(held);
            }
            (2, name) if parent == "pPr" => {
                let held = self.properties.get_or_insert_default();
                match name {
                    "rPr" => held.mark = Some((whole, open.open)),
                    "sectPr" | "pPrChange" => {
                        held.section |= name == "sectPr";
                        if held.mark_place == 0 {
                            held.mark_place = whole.0;
                        }
                    }
                    _ => held.look.push_str(raw),
                }
            }
            (3, name)
                if parent == "rPr"
                    && !matches!(name, "ins" | "del" | "moveFrom" | "moveTo" | "rPrChange") =>
            {
                self.properties
                    .get_or_insert_default()
                    .mark_look
                    .push_str(raw);
            }
            _ => {}
        }
    }
}

/// Reads one part. Elements with another prefix than `w:` are not looked into.
pub(super) fn scan(part: usize, xml: &[u8]) -> Result<Found, ParseError> {
    let mut reader = Reader::from_reader(xml);
    let mut scan = Scan {
        part,
        ..Scan::default()
    };
    let mut started = false;
    let mut done = false;
    loop {
        let from = position(&reader)?;
        let event = reader.read_event().map_err(|_| ParseError::Xml)?;
        let place = (from, position(&reader)?);
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.name();
                let name: &str = name.as_ref();
                if done {
                    return Err(ParseError::Xml);
                }
                started = true;
                let local = name.strip_prefix("w:").unwrap_or_default();
                if scan.stack.is_empty() && local.is_empty() {
                    return Err(ParseError::Unsupported(
                        "Word document with unusual element names".into(),
                    ));
                }
                scan.start(local, tag, place)?;
                if matches!(event, Event::Empty(_)) {
                    scan.end(xml, (place.1, place.1))?;
                }
            }
            Event::End(_) => scan.end(xml, place)?,
            Event::Text(text) => scan.characters(&text.xml10_content()),
            Event::CData(text) => scan.characters(&text.xml10_content()),
            Event::GeneralRef(reference) => {
                if let Some(ch) = reference.resolve_char_ref().map_err(|_| ParseError::Xml)? {
                    scan.characters(ch.encode_utf8(&mut [0; 4]));
                } else {
                    let text = quick_xml::escape::resolve_predefined_entity(reference.as_ref())
                        .ok_or(ParseError::Xml)?;
                    scan.characters(text);
                }
            }
            Event::DocType(_) => return Err(ParseError::Xml),
            Event::Eof if done => break,
            Event::Eof => return Err(ParseError::Xml),
            _ => {}
        }
        done = started && scan.stack.is_empty();
    }
    Ok(Found {
        paragraphs: scan.paragraphs,
        original: scan.original,
        last_mark: scan.last_mark,
    })
}
