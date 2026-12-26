use quick_xml::events::Event;
use quick_xml::Reader;

use super::ooxml::{visit, Package, Xml};
use super::ParseError;
use crate::math::{attach, extract_math, office_math, Element, Markup};
use crate::math::{Math, MathFormat, MathPlace, Piece};

/// Reads the formulas of an HTML page. Their places count bytes of the page as UTF-8 text.
pub(super) fn html(bytes: &[u8]) -> Vec<Math> {
    extract_math(&lattice_text::legacy::decode_text(bytes).text, Markup::Html)
}

/// Reads the formulas of a Word document: its body, then headers, footers and notes by name.
///
/// A part that cannot be read leaves one unreadable formula without a source text.
pub(super) fn docx(bytes: &[u8]) -> Result<Vec<Math>, ParseError> {
    let mut package = Package::open(bytes)?;
    let main = package
        .relationships("")?
        .into_values()
        .find(|rel| rel.relation_type.ends_with("/officeDocument"))
        .ok_or(ParseError::Xml)?
        .path;
    let kinds = ["/header", "/footer", "/footnotes", "/endnotes"];
    let mut names: Vec<String> = match package.relationships(&main) {
        Ok(relationships) => relationships
            .into_values()
            .filter(|rel| kinds.iter().any(|kind| rel.relation_type.ends_with(kind)))
            .map(|rel| rel.path)
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names.dedup();
    names.insert(0, main);
    let mut formulas = Vec::new();
    let mut pieces = Vec::new();
    for name in names {
        let read = package
            .part(&name)
            .and_then(|xml| part(&xml, &name, &mut formulas, &mut pieces));
        if read.is_err() {
            let place = MathPlace {
                part: Some(name),
                ..MathPlace::default()
            };
            formulas.push(Math::unreadable(MathFormat::Omml, "", place));
        }
    }
    attach(&pieces, &mut formulas);
    Ok(formulas)
}

fn position(reader: &Reader<&[u8]>) -> Result<usize, ParseError> {
    usize::try_from(reader.buffer_position()).map_err(|_| ParseError::Limit)
}

fn part(
    xml: &[u8],
    name: &str,
    formulas: &mut Vec<Math>,
    pieces: &mut Vec<Piece>,
) -> Result<(), ParseError> {
    let mut reader = Reader::from_reader(xml);
    let mut paragraphs = 0;
    let mut open_paragraphs = Vec::new();
    let mut display = 0usize;
    let mut skipped = 0usize;
    let mut in_text = false;
    let mut formula: Option<(usize, usize)> = None;
    let mut level = 0usize;
    loop {
        let start = position(&reader)?;
        let event = reader.read_event().map_err(|_| ParseError::Xml)?;
        let end = position(&reader)?;
        match event {
            Event::Start(_) => level += 1,
            Event::End(_) => level = level.saturating_sub(1),
            _ => {}
        }
        match &event {
            Event::Start(tag) => match (tag.local_name().as_ref(), &mut formula) {
                ("oMath", Some((_, depth))) => *depth += 1,
                (_, Some(_)) => {}
                ("oMath", None) => formula = Some((start, 1)),
                ("oMathPara", None) => display += 1,
                ("del" | "moveFrom" | "Fallback", None) => skipped += 1,
                ("p", None) => {
                    open_paragraphs.push(paragraphs);
                    paragraphs += 1;
                }
                ("t", None) => in_text = true,
                _ => {}
            },
            Event::Empty(tag) if formula.is_none() => match tag.local_name().as_ref() {
                "p" => paragraphs += 1,
                "tab" | "br" | "cr" => pieces.push(Piece::Text(" ".into())),
                _ => {}
            },
            Event::End(tag) => match (tag.local_name().as_ref(), &mut formula) {
                ("oMath", Some((from, depth))) => {
                    *depth -= 1;
                    if *depth == 0 {
                        let range = (*from, end);
                        formula = None;
                        if skipped == 0 {
                            let place = MathPlace {
                                part: Some(name.to_string()),
                                paragraph: open_paragraphs.last().copied(),
                                range,
                            };
                            pieces.push(Piece::Formula(formulas.len()));
                            formulas.push(read(&xml[range.0..range.1], display > 0, place)?);
                        }
                    }
                }
                (_, Some(_)) => {}
                ("oMathPara", None) => display = display.saturating_sub(1),
                ("del" | "moveFrom" | "Fallback", None) => skipped = skipped.saturating_sub(1),
                ("p", None) => {
                    open_paragraphs.pop();
                    pieces.push(Piece::Text("\n\n".into()));
                }
                ("t", None) => in_text = false,
                _ => {}
            },
            Event::Text(text) if in_text && skipped == 0 && formula.is_none() => {
                pieces.push(Piece::Text(text.xml10_content().into_owned()));
            }
            Event::GeneralRef(reference) if in_text && skipped == 0 && formula.is_none() => {
                let named = quick_xml::escape::resolve_predefined_entity(reference.as_ref());
                let number = reference.resolve_char_ref().ok().flatten();
                let text = named.map(str::to_string).or(number.map(String::from));
                pieces.extend(text.map(Piece::Text));
            }
            Event::Eof if level == 0 => return Ok(()),
            Event::Eof => return Err(ParseError::Xml),
            _ => {}
        }
    }
}

fn read(source: &[u8], display: bool, place: MathPlace) -> Result<Math, ParseError> {
    let text = std::str::from_utf8(source).map_err(|_| ParseError::Xml)?;
    Ok(match element(source) {
        Ok(element) => office_math(&element, text, display, place),
        Err(_) => Math::unreadable(MathFormat::Omml, text, place),
    })
}

fn element(source: &[u8]) -> Result<Element, ParseError> {
    let mut open: Vec<Element> = Vec::new();
    let mut root = None;
    visit(source, "oMath", |event, _| {
        match event {
            Xml::Start(tag) => {
                let mut element = Element {
                    name: tag.local_name().as_ref().to_string(),
                    ..Element::default()
                };
                for attribute in tag.attributes() {
                    let attribute = attribute.map_err(|_| ParseError::Xml)?;
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map_err(|_| ParseError::Xml)?;
                    let name = attribute.key.local_name().as_ref().to_string();
                    element.attributes.push((name, value.into_owned()));
                }
                open.push(element);
            }
            Xml::Text(text) => {
                if let Some(element) = open.last_mut() {
                    element.text.push_str(text);
                }
            }
            Xml::End(_) => {
                if let Some(done) = open.pop() {
                    match open.last_mut() {
                        Some(parent) => parent.children.push(done),
                        None => root = Some(done),
                    }
                }
            }
        }
        Ok(())
    })?;
    root.ok_or(ParseError::Xml)
}
