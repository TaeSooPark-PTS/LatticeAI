use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use lattice_knowledge::archive_limits::{
    self, ArchiveBudget, MAX_DOC_ENTRIES, MAX_DOC_ENTRY_BYTES, MAX_DOC_EXPANDED_BYTES,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use zip::ZipArchive;

use super::ParseError;

pub(super) struct Package<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    names: HashSet<String>,
    opened: ArchiveBudget,
}

impl<'a> Package<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, ParseError> {
        let mut archive = ZipArchive::new(Cursor::new(bytes))?;
        let mut budget = ArchiveBudget::with_limits(
            MAX_DOC_ENTRIES,
            MAX_DOC_ENTRY_BYTES,
            MAX_DOC_EXPANDED_BYTES,
        );
        let mut names = HashSet::new();
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index)?;
            budget
                .add_entry(entry.size())
                .map_err(|_| ParseError::Limit)?;
            let name = entry.name()?;
            if entry.enclosed_name().is_none()
                || name.contains('\\')
                || name.split('/').any(|part| matches!(part, "." | ".."))
                || !names.insert(name.to_string())
                || entry.is_symlink()
            {
                return Err(ParseError::Part(name.into()));
            }
        }
        let mut package = Self {
            archive,
            names,
            opened: ArchiveBudget::with_limits(
                MAX_DOC_ENTRIES,
                MAX_DOC_ENTRY_BYTES,
                MAX_DOC_EXPANDED_BYTES,
            ),
        };
        let types = package.part("[Content_Types].xml")?;
        visit(&types, "Types", |_, _| Ok(()))?;
        Ok(package)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    pub fn part(&mut self, name: &str) -> Result<Vec<u8>, ParseError> {
        let entry = self.archive.by_name(name)?;
        let size = entry.size();
        self.opened.add_entry(size).map_err(|_| ParseError::Limit)?;
        let bytes = archive_limits::read_bounded(entry, size).map_err(|error| {
            if error.to_string() == archive_limits::limit_error().to_string() {
                ParseError::Limit
            } else {
                ParseError::Part(name.into())
            }
        })?;
        if bytes.len() as u64 != size {
            return Err(ParseError::Part(name.into()));
        }
        Ok(bytes)
    }

    pub fn relationships(
        &mut self,
        source: &str,
    ) -> Result<HashMap<String, Relationship>, ParseError> {
        let (parent, file) = source.rsplit_once('/').unwrap_or(("", source));
        let prefix = if parent.is_empty() {
            String::new()
        } else {
            format!("{parent}/")
        };
        let xml = self.part(&format!("{prefix}_rels/{file}.rels"))?;
        let mut entries = HashMap::new();
        visit(&xml, "Relationships", |event, depth| {
            if let Xml::Start(tag) = event {
                if depth == 2
                    && tag.local_name().as_ref() == "Relationship"
                    && attribute(tag, "TargetMode")?.as_deref() != Some("External")
                {
                    let id = required(tag, "Id")?;
                    let target = required(tag, "Target")?;
                    let relation_type = required(tag, "Type")?;
                    let path = resolve_part(parent, &target)?;
                    if entries
                        .insert(
                            id,
                            Relationship {
                                path,
                                relation_type,
                            },
                        )
                        .is_some()
                    {
                        return Err(ParseError::Xml);
                    }
                }
            }
            Ok(())
        })?;
        Ok(entries)
    }
}

pub(super) struct Relationship {
    pub path: String,
    pub relation_type: String,
}

fn resolve_part(parent: &str, target: &str) -> Result<String, ParseError> {
    if target.contains(['\\', ':', '?', '#', '\0']) || target.starts_with("//") {
        return Err(ParseError::Part(target.into()));
    }
    let mut path: Vec<_> = if target.starts_with('/') || parent.is_empty() {
        Vec::new()
    } else {
        parent.split('/').collect()
    };
    for part in target.trim_start_matches('/').split('/') {
        match part {
            "" => return Err(ParseError::Part(target.into())),
            "." => {}
            ".." => {
                if path.pop().is_none() {
                    return Err(ParseError::Part(target.into()));
                }
            }
            _ => path.push(part),
        }
    }
    if path.is_empty() {
        return Err(ParseError::Part(target.into()));
    }
    Ok(path.join("/"))
}

pub(super) enum Xml<'a> {
    Start(&'a BytesStart<'a>),
    End(&'a str),
    Text(&'a str),
}

pub(super) fn visit(
    bytes: &[u8],
    root: &str,
    mut handle: impl FnMut(Xml<'_>, usize) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    let mut reader = Reader::from_reader(bytes);
    let mut depth = 0;
    let mut seen_root = false;
    loop {
        let event = reader.read_event().map_err(|_| ParseError::Xml)?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                if depth == 0 {
                    if seen_root || tag.local_name().as_ref() != root {
                        return Err(ParseError::Xml);
                    }
                    seen_root = true;
                }
                if depth >= 128 {
                    return Err(ParseError::Limit);
                }
                for attr in tag.attributes() {
                    attr.map_err(|_| ParseError::Xml)?;
                }
                depth += 1;
                handle(Xml::Start(tag), depth)?;
                if matches!(event, Event::Empty(_)) {
                    handle(Xml::End(tag.local_name().as_ref()), depth)?;
                    depth -= 1;
                }
            }
            Event::End(tag) => {
                handle(Xml::End(tag.local_name().as_ref()), depth)?;
                depth -= 1;
            }
            Event::Text(text) => {
                let text = text.xml10_content();
                if depth == 0 && !text.trim().is_empty() {
                    return Err(ParseError::Xml);
                }
                handle(Xml::Text(&text), depth)?;
            }
            Event::CData(text) if depth != 0 => {
                let text = text.xml10_content();
                handle(Xml::Text(&text), depth)?;
            }
            Event::GeneralRef(reference) if depth != 0 => {
                if let Some(ch) = reference.resolve_char_ref().map_err(|_| ParseError::Xml)? {
                    handle(Xml::Text(ch.encode_utf8(&mut [0; 4])), depth)?;
                } else {
                    let text = quick_xml::escape::resolve_predefined_entity(reference.as_ref())
                        .ok_or(ParseError::Xml)?;
                    handle(Xml::Text(text), depth)?;
                }
            }
            Event::Eof if seen_root && depth == 0 => return Ok(()),
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
            _ => return Err(ParseError::Xml),
        }
    }
}

pub(super) fn attribute(tag: &BytesStart<'_>, name: &str) -> Result<Option<String>, ParseError> {
    tag.try_get_attribute(name)
        .map_err(|_| ParseError::Xml)?
        .map(|attribute| {
            attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map(|value| value.into_owned())
                .map_err(|_| ParseError::Xml)
        })
        .transpose()
}

pub(super) fn required(tag: &BytesStart<'_>, name: &str) -> Result<String, ParseError> {
    attribute(tag, name)?.ok_or(ParseError::Xml)
}

pub(super) fn relationship_id(tag: &BytesStart<'_>) -> Result<String, ParseError> {
    let mut id = None;
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(|_| ParseError::Xml)?;
        if attribute.key.as_ref().ends_with(":id") {
            if id.is_some() {
                return Err(ParseError::Xml);
            }
            id = Some(
                attribute
                    .normalized_value(XmlVersion::Implicit1_0)
                    .map_err(|_| ParseError::Xml)?
                    .into_owned(),
            );
        }
    }
    id.ok_or(ParseError::Xml)
}
