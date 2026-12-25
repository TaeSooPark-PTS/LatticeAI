//! Reads a finished presentation again and measures whether its text stays in its place.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use super::fit::{paragraph_height, points, Frame};
use super::pages::INDENT;
use crate::Result;

/// A text that needs more room than its place on the slide has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overflow {
    /// The number of the slide, from 1.
    pub slide: usize,
    pub place: String,
}

struct Shape {
    place: String,
    frame: Option<Frame>,
    paragraphs: Vec<(String, f64)>,
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    element
        .try_get_attribute(name)
        .ok()
        .flatten()
        .map(|found| found.value.into_owned())
}

fn number(element: &BytesStart<'_>, name: &str) -> i64 {
    attribute(element, name)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn shapes(xml: &str) -> Result<Vec<Shape>> {
    let mut reader = Reader::from_str(xml);
    let mut found: Vec<Shape> = Vec::new();
    let mut in_text = false;
    loop {
        match reader.read_event()? {
            Event::Start(element) | Event::Empty(element) => {
                let name = element.name();
                if name.as_ref() == "p:sp" {
                    found.push(Shape {
                        place: String::new(),
                        frame: None,
                        paragraphs: Vec::new(),
                    });
                    continue;
                }
                let Some(shape) = found.last_mut() else {
                    continue;
                };
                match name.as_ref() {
                    "p:ph" => {
                        shape.place = attribute(&element, "idx")
                            .or_else(|| attribute(&element, "type"))
                            .unwrap_or_default();
                    }
                    "a:off" => {
                        shape.frame = Some(Frame::new(
                            number(&element, "x"),
                            number(&element, "y"),
                            0,
                            0,
                        ));
                    }
                    "a:ext" => {
                        if let Some(frame) = &mut shape.frame {
                            frame.width = number(&element, "cx");
                            frame.height = number(&element, "cy");
                        }
                    }
                    "a:p" => shape.paragraphs.push((String::new(), 0.0)),
                    "a:br" => {
                        if let Some((text, _)) = shape.paragraphs.last_mut() {
                            text.push('\n');
                        }
                    }
                    "a:rPr" => {
                        if let Some((_, size)) = shape.paragraphs.last_mut() {
                            *size = size.max(number(&element, "sz") as f64 / 100.0);
                        }
                    }
                    "a:t" => in_text = true,
                    _ => {}
                }
            }
            Event::Text(text) if in_text => {
                if let Some((all, _)) = found.last_mut().and_then(|s| s.paragraphs.last_mut()) {
                    let raw = text.to_string();
                    all.push_str(&quick_xml::escape::unescape(&raw).unwrap_or_default());
                }
            }
            Event::GeneralRef(entity) if in_text => {
                if let Some((all, _)) = found.last_mut().and_then(|s| s.paragraphs.last_mut()) {
                    let raw = format!("&{};", &*entity);
                    all.push_str(&quick_xml::escape::unescape(&raw).unwrap_or_default());
                }
            }
            Event::End(element) if element.name().as_ref() == "a:t" => in_text = false,
            Event::Eof => return Ok(found),
            _ => {}
        }
    }
}

/// Every text of a presentation that leaves its place, by the layouts of the file itself.
pub fn overflowing_text(presentation: &[u8]) -> Result<Vec<Overflow>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(presentation))?;
    let mut read = |name: &str| -> Result<Option<String>> {
        match archive.by_name(name) {
            Ok(mut part) => {
                let mut text = String::new();
                part.read_to_string(&mut text)?;
                Ok(Some(text))
            }
            Err(zip::result::ZipError::FileNotFound) => Ok(None),
            Err(error) => Err(error.into()),
        }
    };
    let mut layouts: HashMap<String, HashMap<String, Frame>> = HashMap::new();
    let mut overflows = Vec::new();
    for slide in 1.. {
        let Some(xml) = read(&format!("ppt/slides/slide{slide}.xml"))? else {
            break;
        };
        let relations =
            read(&format!("ppt/slides/_rels/slide{slide}.xml.rels"))?.unwrap_or_default();
        let layout = relations
            .split_once("../slideLayouts/")
            .and_then(|(_, rest)| rest.split('"').next())
            .unwrap_or_default()
            .to_string();
        if !layouts.contains_key(&layout) {
            let xml = read(&format!("ppt/slideLayouts/{layout}"))?.unwrap_or_default();
            let places = shapes(&xml)?
                .into_iter()
                .filter_map(|shape| Some((shape.place, shape.frame?)))
                .collect();
            layouts.insert(layout.clone(), places);
        }
        for shape in shapes(&xml)? {
            let given = layouts
                .get(&layout)
                .and_then(|places| places.get(&shape.place));
            let Some(frame) = shape.frame.or(given.copied()) else {
                overflows.push(Overflow {
                    slide,
                    place: shape.place,
                });
                continue;
            };
            let indent = if shape.place == "title" { 0 } else { INDENT };
            let width = points(frame.width - indent);
            let needed: f64 = shape
                .paragraphs
                .iter()
                .map(|(text, size)| paragraph_height(text, size.max(1.0), width))
                .sum();
            if needed > points(frame.height) + 0.5 {
                overflows.push(Overflow {
                    slide,
                    place: shape.place,
                });
            }
        }
    }
    Ok(overflows)
}
